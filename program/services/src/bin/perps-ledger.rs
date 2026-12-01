//! The ledger: what the perps program has traded and earned, written as JSON files for the
//! dashboard and for each partner. It reads the chain and signs nothing: it takes no key.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use whether_perps_services::cli::{connect_to_read, run, Args, Complaints, Meter};
use whether_perps_services::ledger::{Files, Ledger};
use whether_perps_services::Res;

const USAGE: &str = "\
perps-ledger --network devnet|localnet --program ADDRESS --out DIR --state DIR --schedule FILE
             [--partners FILE] [--registry FILE] [--prices FILE] [--every-secs N] [--once]
  Reads what the perps program has traded and earned and writes it to --out:
    public/summary.json   open interest, volume, turnover, the fees and each deduction, the
                          other streams, net protocol revenue, and what was measured
    public/markets.json   the same for each market and tenor that has traded or is open
    partners/ID.json      each partner's statement for this month, and partners/ID/YYYY-MM.json
                          for each month that had flow
  --state is the ledger's own folder: its records of the chain, which it only adds to, and
  where it has read to. Keep it: without it the chain's history is read again.
  --schedule is the fee schedule. It is applied as accounting: the program charges an amount
  per lot that the platform publishes, and this changes nothing on chain. Every figure says
  whether it was collected on chain or computed from the schedule.
  --partners is partners.json: whose flow each account's is. Without it there are no partners.
  --registry is the platform's (perps-publisher writes it), for each market's name, and
  --prices the price file, for each market's daily move, which notional is made from.
  A pass asks which transaction last named the program, and reads the chain only when that
  has changed. The next pass is --every-secs later (default 300). --once is one pass.
  It signs nothing and takes no key. The RPC's genesis hash is checked against --network
  before anything is read, and mainnet is never allowed. The RPC's address is read from
  WHETHER_RPC_URL and never printed. Once an hour it says what it asked of the RPC.";

fn seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

fn main() -> std::process::ExitCode {
    run("perps-ledger", |raw| -> Res<()> {
        if raw.is_empty() || raw[0] == "--help" {
            println!("{USAGE}");
            return Ok(());
        }
        let options = [
            "network",
            "program",
            "out",
            "state",
            "schedule",
            "partners",
            "registry",
            "prices",
            "every-secs",
        ];
        let args = Args::parse(raw, &options, &["once"])?;
        let every = Duration::from_secs(args.number("every-secs", 300u64)?.max(1));
        let files = Files {
            state: args.path("state")?,
            out: args.path("out")?,
            schedule: args.path("schedule")?,
            partners: args.get("partners").map(Into::into),
            registry: args.get("registry").map(Into::into),
            prices: args.get("prices").map(Into::into),
        };
        let (mut rpc, program) = connect_to_read(&args)?;
        let mut ledger = Ledger::open(program, args.need("network")?, files)?;
        let mut complaints = Complaints::default();
        let mut warned = Complaints::default();
        let mut meter = Meter::new(&rpc);
        loop {
            match ledger.pass(&mut rpc, seconds()) {
                Ok(did) => {
                    if complaints.over() {
                        println!("perps-ledger: working again");
                    }
                    if did.read {
                        println!("perps-ledger: {}", did.line());
                    }
                    let told = did.warnings.join("; ");
                    if told.is_empty() {
                        warned.over();
                    } else if warned.news(&told) {
                        println!("perps-ledger: {told}");
                    }
                }
                Err(error) if args.has("once") => return Err(error),
                Err(error) => {
                    if complaints.news(&error) {
                        eprintln!("perps-ledger: {error}");
                    }
                }
            }
            if args.has("once") {
                return Ok(());
            }
            if let Some(line) = meter.due(&rpc) {
                println!("perps-ledger: {line}");
            }
            std::thread::sleep(every);
        }
    })
}
