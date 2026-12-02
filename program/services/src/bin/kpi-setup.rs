//! The steps of `program/kpi` taken by whoever holds the key for each: initialize it, list
//! the indices and the contracts of the file's approved cards, admit the house, fund its pool
//! and name its quoting key. On devnet these are Ben's to send, or a timer's with the platform's
//! key for the two listings.

use std::time::{SystemTime, UNIX_EPOCH};

use solana_address::Address;
use solana_signer::Signer;
use whether_kpi::state::check_attestors;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::cli::{address, connect, connect_to_read, run, Args, CHAIN_OPTIONS};
use whether_perps_services::kpi::{
    list_contracts, list_indices, side_of, File, Held, Kpi, OptionKind,
};
use whether_perps_services::Res;
use whether_program_core::kpi::Kind;

const USAGE: &str = "\
kpi-setup initialize --platform ADDRESS --attestors ADDRESS[,ADDRESS,ADDRESS] --needed N
                     --window SLOTS --fee-bps N --mint ADDRESS
      Signed by the program's upgrade authority. Names the platform's key, the attestors and
      how many of them must post the same value, the challenge window in slots of this
      cluster, the fee on an entry in hundredths of a percent of the payout, and the mint.
kpi-setup list-indices --file FILE [--from-epoch N]
      Signed by the platform. Lists each index of the file the chain does not hold, as of
      the file's last observation, or as of --from-epoch: the attestor then posts every
      later one. To list a contract whose window has begun, list from the epoch before it.
kpi-setup list-contracts --file FILE [--slot-ms N]
      Signed by the platform. Lists each contract the file says may be listed now: an
      over and under with its level, a range with its two, and each option of a chain as
      a slope with its number and its two levels. A contract of a card that is not
      approved is never listed. The file's moments become slots at --slot-ms a slot
      (default 400).
kpi-setup admit --maker ADDRESS [--remove]
      Signed by the platform. Admits a maker and makes its pool, or takes its admission away.
kpi-setup fund-pool --maker ADDRESS --from TOKEN_ACCOUNT --amount UNITS
      Signed by the holder of TOKEN_ACCOUNT. Pays into a maker's pool.
kpi-setup withdraw-pool --to TOKEN_ACCOUNT --amount UNITS
      Signed by the maker. Takes from its pool what no quote has locked.
kpi-setup set-quoter --quoter ADDRESS
      Signed by the maker. Names the key its quotes are signed with.
kpi-setup set-attestors --attestors ADDRESS[,ADDRESS,ADDRESS] --needed N
kpi-setup set-ring --ring ADDRESS|none
      Signed by the platform. Registers the privacy ring authority PDA allowed to call
      EnterRing, ClaimRing and RefundRing, or clears it with `none`.
kpi-setup pause | resume
kpi-setup withdraw-treasury --to TOKEN_ACCOUNT --amount UNITS
      Signed by the platform.
kpi-setup show
      What the program holds. It needs no key.
  --network devnet|localnet   the cluster this is set up for. The RPC's genesis hash is checked
                              against it before anything is sent, and mainnet is never allowed.
  --program ADDRESS           the index and contract program (program/kpi)
  --keypair FILE              the key this step is signed with, its owner's alone to read
  The RPC's address is read from WHETHER_RPC_URL and never printed.";

fn attestors(args: &Args) -> Res<(Vec<Address>, u8)> {
    let named: Vec<Address> = args
        .need("attestors")?
        .split(',')
        .map(|text| address(text.trim()))
        .collect::<Res<_>>()?;
    let needed: u8 = args.number("needed", 0u8)?;
    let keys: Vec<[u8; 32]> = named.iter().map(|key| key.to_bytes()).collect();
    if !check_attestors(&keys, needed) {
        return Err(
            "the attestors are one to three keys, each once, and --needed is from 1 to how \
             many there are"
                .into(),
        );
    }
    Ok((named, needed))
}

fn shown(held: &Held) -> String {
    let Some(config) = &held.config else {
        return "the program is not initialized".into();
    };
    let mut lines = vec![format!(
        "platform {}, mint {}, {} attestor(s) of whom {} must agree, a window of {} slots, \
         a fee of {} hundredths of a percent{}",
        Address::new_from_array(config.platform),
        Address::new_from_array(config.mint),
        config.attestor_count,
        config.needed,
        config.window,
        config.fee_bps,
        if config.paused {
            ", entries paused"
        } else {
            ""
        }
    )];
    for index in &held.indices {
        let state = &index.state;
        lines.push(format!(
            "index {}: {} at epoch {}, inside {} to {}{}",
            index.id,
            state.index,
            state.epoch,
            state.floor,
            state.cap,
            state.agreed.map_or(String::new(), |agreed| format!(
                ", epoch {} waiting to be final",
                agreed.epoch
            ))
        ));
    }
    for (address, contract) in &held.contracts {
        let state = &contract.state;
        let levels: Vec<String> = state.levels[..usize::from(state.level_count)]
            .iter()
            .map(|level| level.to_string())
            .collect();
        // what the contract is, read from its own account: a slope is an option, a call
        // or a put by its number
        let (what, settled) = match state.kind {
            Kind::Slope => (
                format!(
                    "{} number {}, the slope from {}",
                    OptionKind::of(contract.number).name(),
                    contract.number,
                    levels.join(" to ")
                ),
                format!(", settled at {}", state.sum),
            ),
            Kind::Levels => (
                format!(
                    "level{} {}",
                    if levels.len() == 1 { "" } else { "s" },
                    levels.join(" and ")
                ),
                format!(
                    ", settled {}",
                    side_of(state, state.outcome)
                        .map_or_else(|| state.outcome.to_string(), str::to_uppercase)
                ),
            ),
        };
        lines.push(format!(
            "contract {address}: index {}, epochs {} to {}, {what}, {} of {} counted, {} \
             unit(s) open{}",
            contract.index,
            state.first_epoch,
            state.last_epoch(),
            state.counted,
            state.epochs,
            state.open_units,
            if state.settled {
                settled
            } else {
                String::new()
            }
        ));
    }
    for maker in &held.makers {
        lines.push(format!(
            "maker {}: {}, quotes signed by {}",
            Address::new_from_array(maker.key),
            if maker.admitted {
                "admitted"
            } else {
                "not admitted"
            },
            Address::new_from_array(maker.quoter)
        ));
    }
    lines.push(format!("{} stake(s) open", held.stakes.len()));
    lines.join("\n")
}

fn main() -> std::process::ExitCode {
    run("kpi-setup", |raw| -> Res<()> {
        let Some((command, rest)) = raw.split_first().filter(|(first, _)| *first != "--help")
        else {
            println!("{USAGE}");
            return Ok(());
        };
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend([
            "platform",
            "attestors",
            "needed",
            "window",
            "fee-bps",
            "mint",
            "file",
            "from-epoch",
            "slot-ms",
            "maker",
            "from",
            "to",
            "amount",
            "quoter",
            "ring",
        ]);
        let args = Args::parse(rest, &options, &["remove"])?;
        if command == "show" {
            let (mut rpc, program) = connect_to_read(&args)?;
            println!("{}", shown(&Held::read(&mut rpc, &Kpi { id: program.id })?));
            return Ok(());
        }
        let (mut rpc, program, key) = connect(&args)?;
        let (kpi, who) = (Kpi { id: program.id }, key.pubkey());
        let held = Held::read(&mut rpc, &kpi)?;
        let config = || {
            held.config
                .ok_or("the program is not initialized".to_string())
        };
        let mint = || config().map(|config| Address::new_from_array(config.mint));
        let step = match command.as_str() {
            "initialize" => {
                let (named, needed) = attestors(&args)?;
                let fee: u16 = args.number("fee-bps", u16::MAX)?;
                if args.get("window").is_none() || fee == u16::MAX {
                    return Err("`--window` and `--fee-bps` are needed".into());
                }
                kpi.initialize(
                    &who,
                    &args.address("platform")?,
                    &named,
                    needed,
                    args.number("window", 0u64)?,
                    fee,
                    &args.address("mint")?,
                    &TOKEN_PROGRAM_ID,
                )
            }
            "list-indices" => {
                let file = File::read(&args.path("file")?)?;
                let from = match args.get("from-epoch") {
                    Some(_) => Some(args.number("from-epoch", 0u64)?),
                    None => None,
                };
                for line in list_indices(&mut rpc, &kpi, &key, &file, from)? {
                    println!("kpi-setup: {line}");
                }
                return Ok(());
            }
            "list-contracts" => {
                let file = File::read(&args.path("file")?)?;
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since| since.as_secs());
                let slot_ms: u64 = args.number("slot-ms", 400u64)?;
                for line in list_contracts(&mut rpc, &kpi, &key, &file, now, slot_ms.max(1))? {
                    println!("kpi-setup: {line}");
                }
                return Ok(());
            }
            "admit" => kpi.admit_maker(
                &who,
                &args.address("maker")?,
                !args.has("remove"),
                &mint()?,
                &TOKEN_PROGRAM_ID,
            ),
            "fund-pool" => kpi.fund_pool(
                &who,
                &args.address("maker")?,
                &args.address("from")?,
                &Address::new_from_array(config()?.token_program),
                args.money("amount")?,
            ),
            "withdraw-pool" => kpi.withdraw_pool(
                &who,
                &args.address("to")?,
                &Address::new_from_array(config()?.token_program),
                args.money("amount")?,
            ),
            "set-quoter" => kpi.set_quoter(&who, &args.address("quoter")?),
            "set-attestors" => {
                let (named, needed) = attestors(&args)?;
                kpi.set_attestors(&who, &named, needed)
            }
            "set-ring" => {
                let raw = args.need("ring")?;
                let ring = if raw.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(address(raw)?)
                };
                kpi.set_ring(&who, ring.as_ref())
            }
            "pause" => kpi.set_paused(&who, true),
            "resume" => kpi.set_paused(&who, false),
            "withdraw-treasury" => kpi.withdraw_treasury(
                &who,
                &args.address("to")?,
                &Address::new_from_array(config()?.token_program),
                args.money("amount")?,
            ),
            other => return Err(format!("`{other}` is not a step: see --help")),
        };
        let landed = rpc.send(&[step], &key, &[])?.ok()?;
        println!("kpi-setup: {command} landed in {}", landed.signature);
        Ok(())
    })
}
