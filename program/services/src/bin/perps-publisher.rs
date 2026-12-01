//! The platform's publisher: lists each market of the price file and publishes its terms with
//! every new file. It signs as the platform.

use std::time::Duration;

use maker_log::sha256_hex;
use whether_perps_services::cli::{
    connect, run, Args, Complaints, Meter, CHAIN_OPTIONS, CHAIN_USAGE,
};
use whether_perps_services::publisher::{fund_pass_if_changed, pass_from_files};
use whether_perps_services::Res;

const USAGE: &str = "\
perps-publisher --prices FILE --numbers FILE --registry FILE [--every-secs N]
                [--fund-every-secs N] [--once]
  Lists every market and tenor of the price file the program does not hold, and publishes each
  one's terms. Then, every N seconds (default 30), does so again when the price file has
  changed or when the last pass left something undone. --once does one pass and stops.
  --numbers is the platform's numbers (docs/perps_services.md has the file). Where they name
  the insurance fund, each pass ends by setting the fund's target from what is open, and
  between passes that is done again every --fund-every-secs (default 600), so the target
  follows open interest. Between passes it first asks whether a transaction has named the
  program since the fund was last right, and reads the chain only if one has.
  Once an hour it says what it asked of the RPC.
  --registry is the platform's list of what it has listed. It is written here and read by the
  link and the keeper. Keep it: a market's number is never given to another.";

fn main() -> std::process::ExitCode {
    run("perps-publisher", |raw| -> Res<()> {
        if raw.is_empty() || raw[0] == "--help" {
            println!("{USAGE}\n{CHAIN_USAGE}");
            return Ok(());
        }
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend([
            "prices",
            "numbers",
            "registry",
            "every-secs",
            "fund-every-secs",
        ]);
        let args = Args::parse(raw, &options, &["once"])?;
        let (prices, numbers, registry) = (
            args.path("prices")?,
            args.path("numbers")?,
            args.path("registry")?,
        );
        let every = Duration::from_secs(args.number("every-secs", 30u64)?.max(1));
        let fund_every = Duration::from_secs(args.number("fund-every-secs", 600u64)?.max(1));
        let mut fund_checked = std::time::Instant::now();
        let (mut rpc, program, platform) = connect(&args)?;
        let mut published: Option<String> = None;
        let mut complaints = Complaints::default();
        let mut fund_seen: Option<Option<String>> = None;
        let mut meter = Meter::new(&rpc);
        loop {
            // a price file that cannot be read this turn is read again the next
            let now = std::fs::read(&prices).ok().map(|bytes| sha256_hex(&bytes));
            if now.is_some() && now != published {
                match pass_from_files(&mut rpc, &program, &platform, &prices, &numbers, &registry) {
                    Ok(report) => {
                        complaints.over();
                        fund_checked = std::time::Instant::now();
                        fund_seen = None;
                        println!("perps-publisher: {}", report.line());
                        for (market, tenor, reason) in &report.failed {
                            println!("perps-publisher: {market} {tenor}: {reason}");
                        }
                        // a pass that left something undone is run again next turn
                        published = report.failed.is_empty().then_some(now).flatten();
                    }
                    Err(error) if args.has("once") => return Err(error),
                    Err(error) => {
                        if complaints.news(&error) {
                            eprintln!("perps-publisher: {error}");
                        }
                    }
                }
            } else if fund_checked.elapsed() >= fund_every {
                // between price files: what is open has changed, and the fund's target with it
                fund_checked = std::time::Instant::now();
                match fund_pass_if_changed(&mut rpc, &program, &platform, &numbers, &mut fund_seen)
                {
                    Ok(Some(set)) => println!("perps-publisher: {}", set.line()),
                    Ok(None) => {}
                    Err(error) => {
                        if complaints.news(&error) {
                            eprintln!("perps-publisher: the fund's target was not set: {error}");
                        }
                    }
                }
            }
            if args.has("once") {
                return Ok(());
            }
            if let Some(line) = meter.due(&rpc) {
                println!("perps-publisher: {line}");
            }
            std::thread::sleep(every);
        }
    })
}
