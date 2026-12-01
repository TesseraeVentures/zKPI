//! What a trading desk runs to quote beside the house as a maker of its own (`src/desk.rs`).
//! The platform admits the desk's key and the desk funds its pool with `perps-setup`; from
//! then on this is all it needs.

use maker_state::Key;
use serde_json::Value;
use solana_address::Address;
use solana_signer::Signer;
use whether_perps_services::cli::{
    address, connect, connect_to_read, run, Args, CHAIN_OPTIONS, CHAIN_USAGE,
};
use whether_perps_services::client::Snapshot;
use whether_perps_services::desk::{self, Curves};
use whether_perps_services::layoff::{append_record, lay_off, lots_text, record_line, Reinsurers};
use whether_perps_services::link::Outcome;
use whether_perps_services::registry::Registry;
use whether_perps_services::relayer::token_account;
use whether_perps_services::Res;
use whether_program_core::Side;

const USAGE: &str = "\
perps-desk publish --registry FILE --curves FILE|--prices FILE [--markets A,B] [--for-maker ADDRESS]
      Signed by the desk's maker key. Opens the markets of FILE the desk has not opened, with
      the file's `settings`, then publishes every curve under the desk's next sequences: one
      transaction for each dozen or so markets. A desk moves its prices by publishing again.
      With --prices, the curves are made from a price file by the house's own spread rule, so
      that a maker with a model of its own differs from the house by its model alone; they
      go stale after --stale-after slots (the house's 72,000, eight hours, by default).
      With --markets, only those markets are published, at every tenor the file gives them:
      each market a maker opens costs its key the rent of an account, about 0.0026 SOL.
      With --for-maker, --keypair is that maker's quoting key, which publishes the curves of
      markets the maker has opened and opens none.
perps-desk pause --registry FILE [--market NAME --tenor TENOR] [--for-maker ADDRESS]
perps-desk resume --registry FILE [--market NAME --tenor TENOR] [--for-maker ADDRESS]
      Signed by the desk's maker key, or with --for-maker by its quoting key. Pauses or resumes
      one market, or every market the desk has opened. A paused market fills only what
      reduces the desk's exposure.
perps-desk set-quoter --quoter ADDRESS | --remove
      Signed by the desk's maker key. Names the key that may publish its curves and pause its
      markets, and do nothing else: never fund, withdraw, open a market or touch the vault.
      That key can be made inside a trusted execution environment and never leave it, while
      the maker's key stays in the desk's custody. --remove takes it away at once.
perps-desk attest-terms --maker ADDRESS
      What the desk's enclave needs to attest its next quoting key (docs/zk_tee.md): the nonce
      its proof must carry, and the platform's caps and longest epoch, which its bounds and
      expiry keep within. Signs nothing and takes no --keypair.
perps-desk attest --quoter ADDRESS --bounds JUMP,SPREAD,STALE --expires SLOT --proof FILE
      Signed by the desk's maker key. Names the quoting key with the epoch proof that an
      approved enclave made it and bound it to these bounds and this expiry (FILE is what
      whether-perps-attest-prove wrote). The program verifies the proof itself; from then on
      each update the key publishes keeps within the bounds, until the expiry. On the devnet
      test the enclave is simulated, and its attester is a test key.
perps-desk tags --toxic FILE
      Signed by the desk's maker key. Tags on chain every trader the file lists (the flow
      adapter's toxic.json, a list of traders by address) and clears the tag of each the maker
      has tagged that it no longer lists. A tagged trader may only reduce what they
      hold against the maker, whatever relays their trade. The first tag of a trader costs the
      key the rent of an account, about 0.0014 SOL.
perps-desk limits --registry FILE --max-position LOTS --daily-loss USDC [--market NAME --tenor TENOR]
      Signed by the desk's maker key. In every market the desk has opened, or the one named:
      the most lots one trader may hold against it, and the most it may lose there in a UTC
      day, in test USDC; 0 is none. Past the day's loss only what reduces its exposure fills
      until midnight UTC. The first time in a market costs the key about 0.0015 SOL.
perps-desk layoff --registry FILE --reinsurers FILE [--tokens ADDRESS] [--record DIR]
      Signed by the house's key. The request for quotes from whether.market to the reinsurer
      desks the file names (docs/reinsurer_rfq.md): in each market where the house's net
      position, its inventory as a maker and what it holds as a taker, is past the file's
      `keep` lots, it asks each desk the price of a block back to `back_to` lots, at most
      `most`, and trades the best answer no further from its own fair value than `premium` of
      its half spreads. The block's margin and fee come from --tokens, the house's associated
      token account by default. With --record, each block traded is a line of
      DIR/layoffs.jsonl, which the house's book report reads. On the devnet test the desks are
      simulated and hold test USDC only.
perps-desk apply --name NAME [--quoter ADDRESS] [--relayer URL]
      Signed by the desk's maker key. Asks the platform to admit the desk to quote on the
      test (docs/makers_guide.md): the request holds the key's address, the NAME the desk
      wants shown, its quoting key if it has one, and the time, and the relayer keeps it for
      the platform to read. NAME is the desk's, not a person's. --relayer is the test's
      address, https://weather.whether.market/perps by default. Sends nothing on chain.
perps-desk fund-pool --registry FILE --amount USDC
      Signed by the desk's maker key. Pays USDC of test USDC from the key's own token account
      into the desk's pool, which every position against the desk is settled from. The
      platform must have admitted the desk first.
perps-desk status --maker ADDRESS --registry FILE
      What the chain holds of a maker: its admission, its pool, its sequence, and each market
      it has opened with its curve, its inventory and its traders' net lots. Signs nothing and
      takes no --keypair.
perps-desk start-file --prices FILE --moves N --settings FILE [--stale-after SLOTS]
      Writes a first curves file to standard output: every row of the platform's price file at
      its fair value, with a half spread of N daily moves, and the fill settings of FILE. A
      desk then moves each curve to its own view. Reads nothing from the chain.

The registry names each market's number on the program. The relayer serves it:
  curl -s https://weather.whether.market/perps/api/registry > registry.json";

fn read_json(path: &std::path::Path) -> Res<Value> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn main() -> std::process::ExitCode {
    run("perps-desk", |raw| -> Res<()> {
        let Some((command, rest)) = raw.split_first().filter(|(first, _)| *first != "--help")
        else {
            println!("{USAGE}\n{CHAIN_USAGE}");
            return Ok(());
        };
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend([
            "registry",
            "curves",
            "market",
            "tenor",
            "maker",
            "prices",
            "moves",
            "settings",
            "stale-after",
            "markets",
            "for-maker",
            "quoter",
            "bounds",
            "expires",
            "proof",
            "toxic",
            "max-position",
            "daily-loss",
            "reinsurers",
            "tokens",
            "record",
            "amount",
            "name",
            "relayer",
        ]);
        let args = Args::parse(rest, &options, &["remove"])?;
        if command == "tags" {
            let path = args.path("toxic")?;
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let wanted = whether_perps_services::relayer::toxic::tagged_in(&text)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let (mut rpc, program, key) = connect(&args)?;
            let done = desk::sync_tags(&mut rpc, &program, &key, &wanted)?;
            println!(
                "perps-desk: {} trader(s) tagged, {} cleared; {} listed",
                done.tagged.len(),
                done.cleared.len(),
                wanted.len()
            );
            return Ok(());
        }
        if command == "attest-terms" {
            let maker = args.address("maker")?;
            let (mut rpc, program) = connect_to_read(&args)?;
            let terms = desk::attestation_terms(&mut rpc, &program, &maker)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&terms).map_err(|e| e.to_string())?
            );
            return Ok(());
        }
        if command == "attest" {
            let quoter = args.address("quoter")?;
            let bounds = desk::bounds_of(args.need("bounds")?)?;
            let expires: u64 = args.number("expires", 0u64)?;
            if expires == 0 {
                return Err("give --expires SLOT".into());
            }
            let proof = read_json(&args.path("proof")?)?;
            let (mut rpc, program, key) = connect(&args)?;
            desk::register_attested(&mut rpc, &program, &key, &quoter, &bounds, expires, &proof)?;
            println!(
                "perps-desk: {quoter} is attested for {} until slot {expires}",
                key.pubkey()
            );
            return Ok(());
        }
        if command == "set-quoter" {
            let quoter = match (args.get("quoter"), args.has("remove")) {
                (Some(_), false) => Some(args.address("quoter")?),
                (None, true) => None,
                _ => return Err("give --quoter ADDRESS or --remove".into()),
            };
            let (mut rpc, program, key) = connect(&args)?;
            desk::set_quoter(&mut rpc, &program, &key, quoter.as_ref())?;
            match quoter {
                Some(quoter) => println!(
                    "perps-desk: {quoter} may now publish and pause for {}",
                    key.pubkey()
                ),
                None => println!("perps-desk: {} has no quoting key now", key.pubkey()),
            }
            return Ok(());
        }
        let for_maker = match args.get("for-maker") {
            Some(_) => Some(args.address("for-maker")?),
            None => None,
        };
        if command == "apply" {
            // a request to the relayer: it reads no chain and sends nothing on one
            let key = whether_perps_services::keys::load(&args.path("keypair")?)?;
            let quoter = match args.get("quoter") {
                Some(_) => Some(args.address("quoter")?),
                None => None,
            };
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_secs();
            let body = desk::application(&key, args.need("name")?, quoter.as_ref(), at);
            let base = args
                .get("relayer")
                .unwrap_or("https://weather.whether.market/perps")
                .trim_end_matches('/');
            let url = format!("{base}/api/makers/apply");
            let answer = match ureq::post(&url).send_json(body) {
                Ok(response) => response.into_json::<Value>().map_err(|e| e.to_string())?,
                Err(ureq::Error::Status(_, response)) => {
                    let refused: Value = response.into_json().unwrap_or(Value::Null);
                    return Err(format!(
                        "the relayer refused the request: {}",
                        refused["message"].as_str().unwrap_or("no reason given")
                    ));
                }
                Err(error) => return Err(format!("{url}: {error}")),
            };
            println!(
                "perps-desk: the request to quote as {} was received. {}",
                answer["name"].as_str().unwrap_or(""),
                answer["next"].as_str().unwrap_or("")
            );
            return Ok(());
        }
        if command == "start-file" {
            let prices = std::fs::read(args.path("prices")?).map_err(|e| e.to_string())?;
            let settings = read_json(&args.path("settings")?)?;
            let made = desk::curves_from_prices(
                &prices,
                args.need("moves")?,
                args.number("stale-after", 9_000u64)?,
                &settings,
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&made).map_err(|e| e.to_string())?
            );
            return Ok(());
        }
        let registry = Registry::from_json(&read_json(&args.path("registry")?)?)?;
        match command.as_str() {
            "status" => {
                let (mut rpc, program) = connect_to_read(&args)?;
                let shown = desk::status(&mut rpc, &program, &args.address("maker")?, &registry)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&shown).map_err(|e| e.to_string())?
                );
                Ok(())
            }
            "publish" => {
                let curves = match (args.get("curves"), args.get("prices")) {
                    (Some(_), None) => Curves::read(&args.path("curves")?)?,
                    (None, Some(_)) => {
                        let path = args.path("prices")?;
                        let bytes =
                            std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                        desk::curves_from_price_file(
                            &bytes,
                            &path.display().to_string(),
                            args.number("stale-after", desk::HOUSE_STALE_AFTER_SLOTS)?,
                        )?
                    }
                    _ => return Err("give --curves FILE or --prices FILE".into()),
                };
                let curves = match args.get("markets") {
                    Some(list) => desk::only(curves, &list.split(',').collect::<Vec<_>>())?,
                    None => curves,
                };
                let (mut rpc, program, key) = connect(&args)?;
                match desk::publish(
                    &mut rpc,
                    &program,
                    &key,
                    for_maker.as_ref(),
                    &registry,
                    &curves,
                )? {
                    Outcome::Landed { slot, first, last } => {
                        println!(
                            "perps-desk: {} curves of {} published under sequences {first} to {last}, landed by slot {slot}",
                            curves.entries.len(),
                            for_maker.unwrap_or(key.pubkey())
                        );
                        Ok(())
                    }
                    Outcome::Failed {
                        market,
                        reason,
                        published,
                    } => Err(match published {
                        Some((first, last)) => format!(
                            "stopped at {market}: {reason}. Sequences {first} to {last} landed, \
                             so the markets before it carry the new curves. Publish again."
                        ),
                        None => format!("nothing published: {market}: {reason}"),
                    }),
                }
            }
            "fund-pool" => {
                let (mut rpc, program, key) = connect(&args)?;
                let slot = desk::fund_pool(&mut rpc, &program, &key, args.money("amount")?)?;
                println!(
                    "perps-desk: {} test USDC paid into the pool of {}, in slot {slot}",
                    args.need("amount")?,
                    key.pubkey()
                );
                Ok(())
            }
            "limits" => {
                let which = match (args.get("market"), args.get("tenor")) {
                    (Some(market), Some(tenor)) => Some(vec![Key::new(market, tenor)]),
                    (None, None) => None,
                    _ => return Err("give --market and --tenor together, or neither".into()),
                };
                let lots = maker_log::decimal::parse(
                    args.get("max-position")
                        .ok_or("give --max-position LOTS, or 0 for none")?,
                    3,
                )
                .map_err(|e| format!("--max-position: {e:?}"))?;
                let loss = maker_log::decimal::parse(
                    args.get("daily-loss")
                        .ok_or("give --daily-loss USDC, or 0 for none")?,
                    6,
                )
                .map_err(|e| format!("--daily-loss: {e:?}"))?;
                let (mut rpc, program, key) = connect(&args)?;
                let set = desk::set_limits(
                    &mut rpc,
                    &program,
                    &key,
                    &registry,
                    which.as_deref(),
                    lots,
                    loss,
                )?;
                println!("perps-desk: limits set in {set} market(s)");
                Ok(())
            }
            "layoff" => {
                let path = args.path("reinsurers")?;
                let Reinsurers { desks, settings } =
                    Reinsurers::read(&path)?.ok_or(format!("{}: no such file", path.display()))?;
                let (mut rpc, program, key) = connect(&args)?;
                let tokens = match args.get("tokens") {
                    Some(text) => address(text)?,
                    None => {
                        let config = Snapshot::config_of(&mut rpc, &program)?
                            .ok_or("the program is not initialized")?;
                        token_account(
                            &key.pubkey(),
                            &Address::new_from_array(config.mint),
                            &Address::new_from_array(config.token_program),
                        )
                    }
                };
                let done = lay_off(&mut rpc, &program, &key, &tokens, &desks, &settings)?;
                if let Some(folder) = args.get("record") {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_err(|e| e.to_string())?
                        .as_nanos() as u64;
                    let lines: Vec<serde_json::Value> = done
                        .iter()
                        .filter_map(|block| {
                            let key = registry.key(block.block.id)?;
                            record_line(block, &key.market, &key.tenor, now)
                        })
                        .collect();
                    append_record(std::path::Path::new(folder), &lines)?;
                }
                if done.is_empty() {
                    println!(
                        "perps-desk: no net position is past {} lots",
                        lots_text(settings.keep_lots)
                    );
                }
                for block in &done {
                    let name = registry
                        .key(block.block.id)
                        .map_or(format!("{:?}", block.block.id), |k| {
                            format!("{} {}", k.market, k.tenor)
                        });
                    let side = if block.block.side == Side::Sell {
                        "sell"
                    } else {
                        "buy"
                    };
                    let asked = format!(
                        "{name}: net {}, {side} {} lots, {} answer(s)",
                        lots_text(block.block.net),
                        lots_text(block.block.lots),
                        block.answers.len()
                    );
                    match (block.taken, block.landed) {
                        (Some(taken), true) => println!(
                            "{asked}; traded with {} at {:.6}",
                            taken.desk,
                            taken.price as f64 / 1e6
                        ),
                        (Some(taken), false) => println!(
                            "{asked}; the trade with {} at {:.6} failed",
                            taken.desk,
                            taken.price as f64 / 1e6
                        ),
                        (None, _) => println!("{asked}; none within the premium"),
                    }
                }
                Ok(())
            }
            "pause" | "resume" => {
                let which = match (args.get("market"), args.get("tenor")) {
                    (Some(market), Some(tenor)) => Some(vec![Key::new(market, tenor)]),
                    (None, None) => None,
                    _ => return Err("give --market and --tenor together, or neither".into()),
                };
                let (mut rpc, program, key) = connect(&args)?;
                let changed = desk::set_paused(
                    &mut rpc,
                    &program,
                    &key,
                    for_maker.as_ref(),
                    &registry,
                    which.as_deref(),
                    command == "pause",
                )?;
                println!("perps-desk: {command}d {changed} market(s)");
                Ok(())
            }
            other => Err(format!(
                "`{other}` is not a command. perps-desk --help lists them"
            )),
        }
    })
}
