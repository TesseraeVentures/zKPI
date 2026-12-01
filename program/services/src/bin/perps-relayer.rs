//! The relayer: what a visitor's browser talks to in order to trade on the perps program. It
//! reads the chain for the page, gives test tokens, and pays the fee of a transaction the
//! visitor's own browser signs. It holds a key of its own and never a visitor's.

use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use whether_perps_services::cli::{connect, now_ns, run, Args, Meter, CHAIN_OPTIONS, CHAIN_USAGE};
use whether_perps_services::layoff::Reinsurers;
use whether_perps_services::net::Server;
use whether_perps_services::relayer::{
    large_path, maker_names_in, Applications, MakersRecord, QuoteLog, Relayer, Settings, ToxicList,
    VaultRecord,
};
use whether_perps_services::Res;

const USAGE: &str = "\
perps-relayer --maker ADDRESS --registry FILE --listen ADDR [--prices FILE] [--site DIR]
              [--prefix PATH] [--faucet-tokens UNITS] [--faucet-every-secs N]
              [--faucet-hourly N] [--relays-per-minute N] [--max-positions N] [--max-lots N]
              [--fresh-secs N] [--partners DIR] [--ledger DIR] [--key-requests-per-minute N]
              [--key-relays-per-minute N] [--bulk-most N] [--stream-most N] [--send-gap-ms N]
              [--meter-secs N] [--vault-record FILE] [--makers-record FILE] [--applications FILE] [--maker-names FILE]
              [--quote-log DIR] [--toxic FILE] [--reinsurers FILE]
  Listens on ADDR, which should be the loopback address behind a web server.
  --maker is the maker visitors trade against: the house. --registry is the platform's
  (perps-publisher writes it). --prices is the price file, for each market's unit.
  --site is a folder of pages to serve beside the API, and --prefix what the API's
  addresses begin with before /api (default /perps).
  The key (--keypair) is the relayer's own. It pays each relayed transaction's fee and a
  first position's rent, and holds the test tokens the faucet gives: --faucet-tokens at a
  time (default 1000), to one address every --faucet-every-secs (default 3600), at most
  --faucet-hourly times an hour in all (default 30). It relays at most --relays-per-minute
  transactions (default 60), pays the rent of at most --max-positions markets for one
  visitor (default 12), and takes at most --max-lots lots in one trade (default 100).
  A reading of the chain is used for --fresh-secs seconds (default 10). After that it is
  used on for as long as no transaction has named the program, which is one small request to
  find out, and it is read again at once when a transaction this relayer sent has landed.
  --vault-record is where the readings of a share's value of the house's vault are kept, one
  every ten minutes at most, so its page can show the record after a restart.
  --applications is the file of desks' requests to quote (POST makers/apply), one to a line,
  which the platform reads before it admits a desk; without it no request is taken.
  --makers-record is the same for every maker's worth, for the makers' page. With it the
  relayer reads the chain for the record once in ten minutes even when no one is connected,
  about 600 requests a day. --maker-names is a file of addresses and the names the page
  gives those makers.
  --quote-log is a folder for a line on each lot a trader asks the price of or orders, with
  the house's book then and no trader's address, one file a day: the house swarm scores its
  members' quotes against it. --toxic is the list of addresses the house swarm's flow adapter
  has tagged: each is refused a quote or an order that opens or adds to a position, and may
  still reduce or close one. It is read again whenever it changes.
  --reinsurers is the operator's file of reinsurer desks (docs/reinsurer_rfq.md): makers that
  answer only the house's requests for quotes, never offered to a visitor or shown on the
  page. Read when the relayer starts; with no file there are none.
  --partners is the folder with partners.json and api-keys.json, which perps-partner writes
  and this only reads, again whenever they change. Without it no API key is known. A key
  may ask --key-requests-per-minute times (default 300) and have --key-relays-per-minute
  transactions relayed (default 60), counted for that key alone. One bulk request carries
  at most --bulk-most orders (default 20), sent no closer together than --send-gap-ms
  (default 1000). --ledger is the folder the fee ledger writes each partner's statement
  into, as partners/ID.json. The stream at PREFIX/api/stream takes --stream-most
  connections at once (default 64).
  Once an hour it says what it asked of the RPC, or every --meter-secs.";

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn main() -> std::process::ExitCode {
    run("perps-relayer", |raw| -> Res<()> {
        if raw.is_empty() || raw[0] == "--help" {
            println!("{USAGE}\n{CHAIN_USAGE}");
            return Ok(());
        }
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend([
            "maker",
            "registry",
            "listen",
            "prices",
            "site",
            "prefix",
            "faucet-tokens",
            "faucet-every-secs",
            "faucet-hourly",
            "relays-per-minute",
            "max-positions",
            "max-lots",
            "fresh-secs",
            "partners",
            "ledger",
            "key-requests-per-minute",
            "key-relays-per-minute",
            "bulk-most",
            "stream-most",
            "send-gap-ms",
            "meter-secs",
            "vault-record",
            "makers-record",
            "applications",
            "maker-names",
            "reinsurers",
            "quote-log",
            "toxic",
        ]);
        let args = Args::parse(raw, &options, &[])?;
        let listen: SocketAddr = args
            .need("listen")?
            .parse()
            .map_err(|_| "`--listen` is not an address, such as 127.0.0.1:3195".to_string())?;
        let prefix = args.get("prefix").unwrap_or("/perps").trim_end_matches('/');
        if !prefix.is_empty() && !prefix.starts_with('/') {
            return Err("`--prefix` begins with /".into());
        }
        let settings = Settings {
            network: args.need("network")?.to_string(),
            maker: args.address("maker")?,
            registry: args.path("registry")?,
            prices: args.get("prices").map(Into::into),
            site: args.get("site").map(Into::into),
            prefix: prefix.to_string(),
            faucet_tokens: if args.get("faucet-tokens").is_some() {
                args.money("faucet-tokens")?
            } else {
                1_000_000_000
            },
            faucet_every_secs: args.number("faucet-every-secs", 3_600u64)?,
            faucet_hourly: args.number("faucet-hourly", 30usize)?,
            relays_per_minute: args.number("relays-per-minute", 60usize)?,
            max_positions: args.number("max-positions", 12usize)?,
            max_lots: args.number("max-lots", 100i64)?.saturating_mul(1_000),
            fresh_secs: args.number("fresh-secs", 10u64)?,
            partners: args.get("partners").map(Into::into),
            ledger: args.get("ledger").map(Into::into),
            key_requests_per_minute: args.number("key-requests-per-minute", 300usize)?,
            key_relays_per_minute: args.number("key-relays-per-minute", 60usize)?,
            bulk_most: args.number("bulk-most", 20usize)?,
            stream_most: args.number("stream-most", 64usize)?,
            send_gap_ms: args.number("send-gap-ms", 1_000u64)?,
            // the reinsurer desks the house lays off to, which visitors are never offered
            rfq_only: match args.get("reinsurers") {
                Some(path) => Reinsurers::read(std::path::Path::new(path))?
                    .map(|file| file.desks.iter().map(|desk| desk.to_bytes()).collect())
                    .unwrap_or_default(),
                None => Default::default(),
            },
            // a names file not yet written names the makers by their addresses
            maker_names: match args.get("maker-names") {
                Some(path) if std::path::Path::new(path).exists() => {
                    Some(maker_names_in(std::path::Path::new(path))?)
                }
                Some(path) => {
                    println!(
                        "perps-relayer: no maker names at {path}: makers are shown by address"
                    );
                    None
                }
                None => None,
            },
        };
        if settings.faucet_tokens <= 0 || settings.max_lots <= 0 {
            return Err("`--faucet-tokens` and `--max-lots` are more than zero".into());
        }
        if settings.bulk_most == 0 {
            return Err("`--bulk-most` is more than zero".into());
        }
        let meter_secs = args.number("meter-secs", 3_600u64)?.max(1);
        let (mut rpc, program, key) = connect(&args)?;
        let server = Server::bind(listen)?;
        println!(
            "perps-relayer: listening on {} for {}",
            server.address()?,
            settings.network
        );
        let prefix = settings.prefix.clone();
        let mut relayer = Relayer::new(program, &key, settings);
        if let Some(path) = args.get("vault-record") {
            relayer.keep_vault_record(VaultRecord::kept_in(path.into()));
        }
        if let Some(path) = args.get("makers-record") {
            relayer.keep_makers_record(MakersRecord::kept_in(path.into()));
        }
        if let Some(path) = args.get("applications") {
            relayer.keep_applications(Applications::kept_in(path.into()));
        }
        if let Some(path) = args.get("quote-log") {
            relayer.keep_quote_log(QuoteLog::in_folder(path.into()));
        }
        if let Some(path) = args.get("toxic") {
            relayer.keep_toxic_list(ToxicList::from_file(path.into()));
        }
        let mut meter = Meter::every(&rpc, Duration::from_secs(meter_secs));
        loop {
            let polled = server.poll(32, &|path| large_path(&prefix, path), &mut |asked| {
                relayer.handle_asked(&mut rpc, seconds(), asked)
            });
            let now_ms = now_ns() / 1_000_000;
            for stream in polled.streams {
                relayer.attach(Box::new(stream), now_ms);
            }
            // between requests: the stream's clients, and the transactions of bulk requests
            relayer.tick(&mut rpc, now_ms);
            if let Some(line) = meter.due(&rpc) {
                println!(
                    "perps-relayer: {line}, with {} on the stream",
                    relayer.streaming()
                );
            }
            if polled.served == 0 && !relayer.busy() {
                std::thread::sleep(Duration::from_millis(15));
            } else if polled.served == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    })
}
