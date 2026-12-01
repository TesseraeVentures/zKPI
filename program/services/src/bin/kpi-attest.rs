//! The attestor of `program/kpi`: posts each index's next observation from the file
//! `python -m zkpi onchain` writes, makes an agreed one final once its window has passed,
//! counts a contract's epochs and pays its stakes.

use std::time::Duration;

use whether_perps_services::cli::{connect, run, Args, Complaints, Meter, CHAIN_OPTIONS};
use whether_perps_services::kpi::{attest, File, Kpi};
use whether_perps_services::Res;

const USAGE: &str = "\
kpi-attest --file FILE [--every-secs N] [--once]
  --file is what `python -m zkpi onchain` writes: each index's observations, in order, with
  the average the rule gives after each. A pass reads it afresh. For each index the chain
  holds it posts the next observation after the last epoch the chain has stepped, and once
  that observation's challenge window has passed it makes it final. Where the chain's average
  is not the file's it posts nothing more for that index and says so.
  It then sends what anyone may: it counts each contract's epochs as they become final, pays
  every stake of a contract that has settled, pays back every stake of one whose time has run
  out, and closes the record of a quote past its last slot.
  The key (--keypair) is the attestor's: one of those the program names. It posts with it
  and pays every transaction's fee from it. It holds devnet SOL and nothing else.
  A pass is every --every-secs (default 60). --once is one pass.
  --network devnet|localnet   the cluster this is set up for. The RPC's genesis hash is checked
                              against it before anything is sent, and mainnet is never allowed.
  --program ADDRESS           the index and contract program (program/kpi)
  --keypair FILE              the attestor's key, its owner's alone to read
  The RPC's address is read from WHETHER_RPC_URL and never printed.";

fn main() -> std::process::ExitCode {
    run("kpi-attest", |raw| -> Res<()> {
        if raw.is_empty() || raw[0] == "--help" {
            println!("{USAGE}");
            return Ok(());
        }
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend(["file", "every-secs"]);
        let args = Args::parse(raw, &options, &["once"])?;
        let path = args.path("file")?;
        let every = Duration::from_secs(args.number("every-secs", 60u64)?.max(1));
        let (mut rpc, program, key) = connect(&args)?;
        let kpi = Kpi { id: program.id };
        let mut complaints = Complaints::default();
        let mut meter = Meter::new(&rpc);
        loop {
            let pass = File::read(&path).and_then(|file| attest(&mut rpc, &kpi, &key, &file));
            match pass {
                Ok(did) => {
                    if complaints.over() {
                        println!("kpi-attest: working again");
                    }
                    if !did.idle() {
                        println!("kpi-attest: {}", did.line());
                        for refused in &did.failed {
                            println!("kpi-attest: {refused}");
                        }
                    }
                }
                Err(error) if args.has("once") => return Err(error),
                Err(error) => {
                    if complaints.news(&error) {
                        eprintln!("kpi-attest: {error}");
                    }
                }
            }
            if args.has("once") {
                return Ok(());
            }
            if let Some(line) = meter.due(&rpc) {
                println!("kpi-attest: {line}");
            }
            std::thread::sleep(every);
        }
    })
}
