//! The house maker's link: sends what the maker leaves in its outbox, signed as the house,
//! and writes the chain's answers and every fill into a log the maker reads.

use std::time::{Duration, Instant};

use whether_perps_services::cli::{
    connect, now_ns, run, Args, Complaints, Meter, CHAIN_OPTIONS, CHAIN_USAGE,
};
use whether_perps_services::link::{Link, Paths};
use whether_perps_services::Res;

const USAGE: &str = "\
perps-link --outbox DIR --log DIR --journal FILE --registry FILE --prices FILE
           [--every-ms N] [--chain-secs N] [--quiet-secs N] [--once]
  --outbox and --log are the folders `maker run` is given as --chain-outbox and --chain-inbox.
  --journal is this program's own record of what it has reported: keep it.
  --registry is the platform's (perps-publisher writes it). --prices is the price file, for
  the house's own fill settings. Each turn (every N milliseconds, default 1000) it sends what
  is waiting in the outbox. After anything it sent, and --chain-secs (default 10) after a
  look that found a fill, it tells the maker the chain's slot and reports the fills. After a
  look that found none that is in --quiet-secs (default 60). --once is one turn.
  Once an hour it says what it asked of the RPC.";

fn main() -> std::process::ExitCode {
    run("perps-link", |raw| -> Res<()> {
        if raw.is_empty() || raw[0] == "--help" {
            println!("{USAGE}\n{CHAIN_USAGE}");
            return Ok(());
        }
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend([
            "outbox",
            "log",
            "journal",
            "registry",
            "prices",
            "every-ms",
            "chain-secs",
            "quiet-secs",
        ]);
        let args = Args::parse(raw, &options, &["once"])?;
        let paths = Paths {
            outbox: args.path("outbox")?,
            log: args.path("log")?,
            journal: args.path("journal")?,
            registry: args.path("registry")?,
            prices: args.path("prices")?,
        };
        let every = Duration::from_millis(args.number("every-ms", 1_000u64)?.max(100));
        let chain_every = Duration::from_secs(args.number("chain-secs", 10u64)?.max(1));
        let quiet = Duration::from_secs(args.number("quiet-secs", 60u64)?.max(1));
        let (mut rpc, program, house) = connect(&args)?;
        let link = Link {
            program,
            house: &house,
            paths,
        };
        let mut complaints = Complaints::default();
        let quiet = quiet.max(chain_every);
        let mut wait = chain_every;
        let mut meter = Meter::new(&rpc);
        let mut looked: Option<Instant> = None;
        loop {
            let look = looked.is_none_or(|at| at.elapsed() >= wait);
            if look {
                looked = Some(Instant::now());
            }
            match link.step(&mut rpc, now_ns(), look) {
                Ok((sent, fills)) => {
                    if complaints.over() {
                        println!("perps-link: working again");
                    }
                    // the chain was asked this turn: the next asking is soon if it had
                    // something to say, and at the quiet pace if it had not
                    if look || sent > 0 {
                        looked = Some(Instant::now());
                        wait = if sent + fills > 0 { chain_every } else { quiet };
                    }
                    if sent + fills > 0 {
                        println!("perps-link: answered {sent}, reported {fills} fill(s)");
                    }
                }
                Err(error) if args.has("once") => return Err(error),
                Err(error) => {
                    if complaints.news(&error) {
                        eprintln!("perps-link: {error}");
                    }
                }
            }
            if args.has("once") {
                return Ok(());
            }
            if let Some(line) = meter.due(&rpc) {
                println!("perps-link: {line}");
            }
            std::thread::sleep(every);
        }
    })
}
