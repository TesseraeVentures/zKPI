//! The crank of `program/vaults`: it settles a vault whose settlement epoch has come, pays
//! each holding the settlement dealt, gathers what was paid into another account of a
//! vault's, and trades each vault toward its rule's target.

use std::time::{Duration, Instant};

use whether_perps_services::cli::{connect, run, Args, Complaints, Meter, CHAIN_OPTIONS};
use whether_perps_services::vaults::{pass, random_below, Vaults, Watch, WINDOW_SECS};
use whether_perps_services::Res;

const USAGE: &str = "\
vaults-keeper [--every-secs N] [--quiet-secs N] [--window-secs N] [--once]
  A pass asks whether a transaction has named the vault program since the keeper last read
  the chain. If one has, or a moment it waits for has come, it reads the program's vaults
  and holdings and what each vault holds in the perps program, and sends what anyone may:
    - the settlement of a vault whose settlement epoch has begun, once every holding the
      one before dealt is paid;
    - the payment of each holding a settlement dealt, with the vault's margin freed first
      where its cash is short of what is owed;
    - the collection of anything paid into another token account of a vault's;
    - the vault's trade toward its rule's target, in steps the maker's curve fills within a
      hundredth of the index, and then its margin brought to 1x.
  A vault trades at a moment chosen at random within --window-secs (default 7200, two
  hours) after it settles, and for the yield lock after its index is published again.
  The key (--keypair) pays every transaction's fee, and the rent of a token account for an
  owner who has none to be paid into. It signs for nothing else and holds devnet SOL only.
  After a pass that sent something the next is in --every-secs (default 10). After one that
  found nothing to do it is in --quiet-secs (default 60). --once is one pass.
  Once an hour it says what it asked of the RPC.
  --network devnet|localnet   the cluster this is set up for. The RPC's genesis hash is checked
                              against it before anything is sent, and mainnet is never allowed.
  --program ADDRESS           the vault program (program/vaults)
  --keypair FILE              the keeper's key, its owner's alone to read
  The RPC's address is read from WHETHER_RPC_URL and never printed.";

fn main() -> std::process::ExitCode {
    run("vaults-keeper", |raw| -> Res<()> {
        if raw.is_empty() || raw[0] == "--help" {
            println!("{USAGE}");
            return Ok(());
        }
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend(["every-secs", "quiet-secs", "window-secs"]);
        let args = Args::parse(raw, &options, &["once"])?;
        let every = Duration::from_secs(args.number("every-secs", 10u64)?.max(1));
        let quiet = Duration::from_secs(args.number("quiet-secs", 60u64)?.max(1));
        let window_ms = args
            .number("window-secs", WINDOW_SECS)?
            .saturating_mul(1_000);
        let (mut rpc, program, keeper) = connect(&args)?;
        let vaults = Vaults { id: program.id };
        let mut complaints = Complaints::default();
        let mut watch = Watch::default();
        let mut meter = Meter::new(&rpc);
        let started = Instant::now();
        loop {
            let now_ms = started.elapsed().as_millis() as u64;
            let did = pass(
                &mut rpc,
                &vaults,
                &keeper,
                &mut watch,
                now_ms,
                window_ms,
                &mut random_below,
            );
            match did {
                Ok(did) => {
                    if complaints.over() {
                        println!("vaults-keeper: working again");
                    }
                    if !did.idle() {
                        println!("vaults-keeper: {}", did.line());
                        for refused in &did.failed {
                            println!("vaults-keeper: {refused}");
                        }
                    }
                }
                Err(error) if args.has("once") => return Err(error),
                Err(error) => {
                    if complaints.news(&error) {
                        eprintln!("vaults-keeper: {error}");
                    }
                }
            }
            if args.has("once") {
                return Ok(());
            }
            if let Some(line) = meter.due(&rpc) {
                println!("vaults-keeper: {line}");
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
