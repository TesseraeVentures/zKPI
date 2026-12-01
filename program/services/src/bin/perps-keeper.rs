//! A keeper: moves the mark, liquidates positions below maintenance, and closes winners
//! against a maker whose pool is below its floor.

use std::time::{Duration, Instant};

use whether_perps_services::cli::{
    connect, run, Args, Complaints, Meter, CHAIN_OPTIONS, CHAIN_USAGE,
};
use whether_perps_services::keeper::{pass, Watch};
use whether_perps_services::Res;

const USAGE: &str = "\
perps-keeper --tokens ADDRESS [--every-secs N] [--quiet-secs N] [--once]
  --tokens is the keeper's own token account of the program's mint: half of each liquidation's
  penalty is paid into it. A pass asks whether a transaction has named the program since the
  keeper last read the chain. If one has, it reads the program's markets, makers and positions
  and asks for what the rules allow, a vault's requests whose wait is over among it. After a pass that asked for something the next is in
  --every-secs (default 10). After one that found nothing to do it is in --quiet-secs
  (default 60), which is so how long new work may wait to be seen. --once is one pass.
  A mark moves by one step of its limit in a pass, so --every-secs is also how fast a mark
  that is far behind catches up.
  Once an hour it says what it asked of the RPC.";

fn main() -> std::process::ExitCode {
    run("perps-keeper", |raw| -> Res<()> {
        if raw.is_empty() || raw[0] == "--help" {
            println!("{USAGE}\n{CHAIN_USAGE}");
            return Ok(());
        }
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend(["tokens", "every-secs", "quiet-secs"]);
        let args = Args::parse(raw, &options, &["once"])?;
        let tokens = args.address("tokens")?;
        let every = Duration::from_secs(args.number("every-secs", 10u64)?.max(1));
        let quiet = Duration::from_secs(args.number("quiet-secs", 60u64)?.max(1));
        let (mut rpc, program, keeper) = connect(&args)?;
        let mut complaints = Complaints::default();
        let mut watch = Watch::default();
        let mut meter = Meter::new(&rpc);
        let started = Instant::now();
        loop {
            let now_ms = started.elapsed().as_millis() as u64;
            match pass(&mut rpc, &program, &keeper, &tokens, &mut watch, now_ms) {
                Ok(did) => {
                    if complaints.over() {
                        println!("perps-keeper: working again");
                    }
                    if !did.idle() {
                        println!("perps-keeper: {}", did.line());
                        for refused in &did.failed {
                            println!("perps-keeper: {refused}");
                        }
                    }
                }
                Err(error) if args.has("once") => return Err(error),
                Err(error) => {
                    if complaints.news(&error) {
                        eprintln!("perps-keeper: {error}");
                    }
                }
            }
            if args.has("once") {
                return Ok(());
            }
            if let Some(line) = meter.due(&rpc) {
                println!("perps-keeper: {line}");
            }
            // nothing left to do: the chain is asked again at the quiet pace
            std::thread::sleep(if watch.settled() {
                quiet.max(every)
            } else {
                every
            });
        }
    })
}
