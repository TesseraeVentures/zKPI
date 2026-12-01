//! What a depositor's browser talks to for the vaults of `program/vaults`: it reads them for
//! the page, and prepares a deposit, a cancel or a withdrawal as a transaction the
//! depositor's own key has still to sign. It holds one key of its own and never a
//! depositor's.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use maker_run::http::{serve_file, Response};
use whether_perps_services::cli::{connect, run, Args, Meter, CHAIN_OPTIONS};
use whether_perps_services::net::{Reply, Server};
use whether_perps_services::vaults::{Api, ApiSettings, Vaults};
use whether_perps_services::Res;

const USAGE: &str = "\
vaults-api --listen ADDR [--prefix PATH] [--registry FILE] [--site DIR]
           [--requests-per-minute N] [--holdings-per-hour N] [--hold-secs N]
  Listens on ADDR, which should be the loopback address behind a web server.
  The key (--keypair) is the service's own. It pays the fee of each transaction it prepares
  and the rent of a depositor's first holding in a vault, and signs for nothing else: a
  deposit moves a depositor's tokens only under the depositor's own signature. It holds
  devnet SOL only.
  --prefix is what the API's addresses begin with before /api (default /vaults), and --site a
  folder of pages to serve beside it. --registry is the platform's registry of listed
  markets, which names each market a vault trades. At most --requests-per-minute requests
  to prepare a transaction are taken (default 120), and the rent of at most
  --holdings-per-hour first holdings is paid (default 60).
  The pages are answered for --hold-secs (default 20) from one look at the chain. A look asks
  for the newest transaction that names the program and reads again only if there is a new
  one, or after five minutes, so a quiet chain costs one small request a look and none while
  no page asks.
    GET  PREFIX/api/vaults              each vault: its rule, its cap, a share's value at the
                                        last settlement, what waits, when it next settles,
                                        and what it holds at each market's index
    GET  PREFIX/api/holdings?owner=ADDR what an address holds in each vault, and what waits
    GET  PREFIX/api/holders?vault=N     every holding of a vault: positions here are public
    POST PREFIX/api/prepare             {owner, vault, kind: deposit, amount}, {owner, vault,
                                        kind: cancel} or {owner, vault, kind: withdraw,
                                        shares}: a transaction for the owner to sign
    POST PREFIX/api/submit              {id, signature}: the owner's signature, and it is sent
  --network devnet|localnet   the cluster this is set up for. The RPC's genesis hash is checked
                              against it before anything is sent, and mainnet is never allowed.
  --program ADDRESS           the vault program (program/vaults)
  --keypair FILE              the service's own key, its owner's alone to read
  The RPC's address is read from WHETHER_RPC_URL and never printed.";

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn main() -> std::process::ExitCode {
    run("vaults-api", |raw| -> Res<()> {
        if raw.is_empty() || raw[0] == "--help" {
            println!("{USAGE}");
            return Ok(());
        }
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend([
            "listen",
            "prefix",
            "registry",
            "site",
            "requests-per-minute",
            "holdings-per-hour",
            "hold-secs",
        ]);
        let args = Args::parse(raw, &options, &[])?;
        let listen: SocketAddr = args
            .need("listen")?
            .parse()
            .map_err(|_| "`--listen` is an address and a port, as 127.0.0.1:3199".to_string())?;
        let site: Option<PathBuf> = args.get("site").map(PathBuf::from);
        let network = args.need("network")?.to_string();
        let defaults = ApiSettings::new(&network);
        let settings = ApiSettings {
            prefix: args
                .get("prefix")
                .unwrap_or(&defaults.prefix)
                .trim_end_matches('/')
                .to_string(),
            requests_per_minute: args
                .number("requests-per-minute", defaults.requests_per_minute)?,
            holdings_per_hour: args.number("holdings-per-hour", defaults.holdings_per_hour)?,
            hold_secs: args.number("hold-secs", defaults.hold_secs)?,
            registry: args.get("registry").map(PathBuf::from),
            ..defaults
        };
        let (mut rpc, program, key) = connect(&args)?;
        let server = Server::bind(listen)?;
        println!(
            "vaults-api: listening on {} for {}",
            server.address()?,
            settings.network
        );
        let api_path = format!("{}/api/", settings.prefix);
        let mut api = Api::new(Vaults { id: program.id }, key, settings);
        let mut meter = Meter::new(&rpc);
        loop {
            let polled = server.poll(32, &|_| false, &mut |asked| {
                let request = &asked.request;
                Reply::Answer(if request.path.starts_with(&api_path) {
                    api.handle(&mut rpc, seconds(), request)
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
                println!("vaults-api: {line}");
            }
            if polled.served == 0 {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    })
}
