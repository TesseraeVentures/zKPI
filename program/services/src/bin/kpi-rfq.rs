//! The house's quotes on the contracts of `program/kpi`: what a taker's browser talks to. It
//! gives a quote the house's quoting key has signed, in a transaction the taker's own key has
//! still to sign, and sends it once they have. It holds two keys of its own and never a
//! taker's.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use maker_run::http::{serve_file, Response};
use solana_signer::Signer;
use whether_perps_services::cli::{connect, now_ns, run, Args, Meter, CHAIN_OPTIONS};
use whether_perps_services::keys;
use whether_perps_services::kpi::{File, Kpi, Rfq, RfqSettings};
use whether_perps_services::net::{Reply, Server};
use whether_perps_services::Res;

const USAGE: &str = "\
kpi-rfq --maker ADDRESS --quoter FILE --file FILE --listen ADDR [--prefix PATH] [--site DIR]
        [--quotes-per-minute N] [--file-every-secs N] [--hold-secs N] [--slot-ms N]
  Listens on ADDR, which should be the loopback address behind a web server.
  --maker is the house: the maker whose pool backs the quotes. --quoter is the file of the
  house's quoting key, the one the program names for it: it signs each quote and moves no
  money by itself. --file is what `python -m zkpi onchain` writes: the contracts and the
  house's prices, read again every --file-every-secs (default 60).
  The key (--keypair) is the service's own. It pays the fee of each entry and the rent of a
  taker's accounts, which come back to it when they are closed. It holds devnet SOL only.
  --prefix is what the API's addresses begin with before /api (default none), and --site a
  folder of pages to serve beside it. At most --quotes-per-minute quotes are given (default 30).
  The pages are answered for --hold-secs (default 20) from one look at the chain. A look asks
  for the newest transaction that names the program and reads its accounts only if there is
  a new one, so a quiet chain costs two small requests a look and none while no page asks.
  --slot-ms is the cluster's slot in milliseconds (default 400). The chain takes a quote for
  the file's number of slots, and a page is told how many seconds that is.
    GET  PREFIX/api/contracts          the over and unders and the ranges, their state and what
                                       each side is offered at
    GET  PREFIX/api/options            the options: each a call or a put with its strike, its
                                       cap or floor, its state and what each side is offered at
    GET  PREFIX/api/stakes?taker=ADDR  what a taker holds
    POST PREFIX/api/quote              {taker, contract, side, units}: a quote, in a transaction
                                       for the taker to sign. `side` is yes or no for an over
                                       and under, low, mid or high for a range, low or high for
                                       an option, or the side's number.
                                       {taker, legs: [{contract, side, units}, {...}]}: two
                                       quotes prepared together, each in its own transaction
    POST PREFIX/api/enter              {id, signature}: the taker's signature, and it is sent.
                                       {id, signatures: [..]} for two legs: sent in order
  --network devnet|localnet   the cluster this is set up for. The RPC's genesis hash is checked
                              against it before anything is sent, and mainnet is never allowed.
  --program ADDRESS           the index and contract program (program/kpi)
  --keypair FILE              the service's own key, its owner's alone to read
  The RPC's address is read from WHETHER_RPC_URL and never printed.";

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn main() -> std::process::ExitCode {
    run("kpi-rfq", |raw| -> Res<()> {
        if raw.is_empty() || raw[0] == "--help" {
            println!("{USAGE}");
            return Ok(());
        }
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend([
            "maker",
            "quoter",
            "file",
            "listen",
            "prefix",
            "site",
            "quotes-per-minute",
            "file-every-secs",
            "hold-secs",
            "slot-ms",
        ]);
        let args = Args::parse(raw, &options, &[])?;
        let listen: SocketAddr = args
            .need("listen")?
            .parse()
            .map_err(|_| "`--listen` is an address and a port, as 127.0.0.1:3197".to_string())?;
        let path = args.path("file")?;
        let site: Option<PathBuf> = args.get("site").map(PathBuf::from);
        let settings = RfqSettings {
            prefix: args
                .get("prefix")
                .unwrap_or("")
                .trim_end_matches('/')
                .to_string(),
            network: args.need("network")?.to_string(),
            quotes_per_minute: args.number("quotes-per-minute", 30usize)?,
            hold_secs: args.number("hold-secs", 20u64)?,
            slot_ms: args.number("slot-ms", 400u64)?.max(1),
        };
        let reread = Duration::from_secs(args.number("file-every-secs", 60u64)?.max(1));
        let quoter = keys::load(&args.path("quoter")?)?;
        let maker = args.address("maker")?;
        let (mut rpc, program, key) = connect(&args)?;
        if quoter.pubkey() == key.pubkey() {
            return Err("the quoting key and the service's own key are two keys".into());
        }
        let server = Server::bind(listen)?;
        println!(
            "kpi-rfq: listening on {} for {}",
            server.address()?,
            settings.network
        );
        let api = format!("{}/api/", settings.prefix);
        let mut rfq = Rfq::new(
            Kpi { id: program.id },
            maker,
            quoter,
            key,
            settings,
            now_ns() / 1_000_000,
        );
        let mut file = File::read(&path)?;
        let mut read_at = Instant::now();
        let mut meter = Meter::new(&rpc);
        loop {
            if read_at.elapsed() >= reread {
                // a file that cannot be read leaves the last one in force, which goes stale
                match File::read(&path) {
                    Ok(fresh) => file = fresh,
                    Err(error) => eprintln!("kpi-rfq: {error}"),
                }
                read_at = Instant::now();
            }
            let polled = server.poll(32, &|_| false, &mut |asked| {
                let request = &asked.request;
                Reply::Answer(if request.path.starts_with(&api) {
                    rfq.handle(&mut rpc, &file, seconds(), request)
                } else {
                    match (&site, request.method.as_str()) {
                        (Some(site), "GET") if request.path.ends_with('/') => {
                            serve_file(site, &format!("{}index.html", request.path))
                        }
                        (Some(site), "GET") => serve_file(site, &request.path),
                        _ => Response::error(404, "not_found", "There is nothing at this address."),
                    }
                })
            });
            if let Some(line) = meter.due(&rpc) {
                println!("kpi-rfq: {line}");
            }
            if polled.served == 0 {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    })
}
