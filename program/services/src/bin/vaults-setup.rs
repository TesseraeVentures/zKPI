//! The steps of `program/vaults` taken by whoever holds the key for each: initialize it, and
//! make a vault with its rule, its markets and its numbers. On devnet these are Ben's to send.

use solana_address::Address;
use solana_signer::Signer;
use whether_perps_collateral::state::Config as PerpsConfig;
use whether_perps_services::chain::Chain;
use whether_perps_services::cli::{connect, connect_to_read, run, Args, CHAIN_OPTIONS};
use whether_perps_services::client::{Id, Program, Snapshot};
use whether_perps_services::registry::Registry;
use whether_perps_services::vaults::{cap_fits, read, rule_name, rule_named, shown, Vaults};
use whether_perps_services::Res;
use whether_program_core::vault::MAX_MARKETS;
use whether_vaults::instruction::Made;

const USAGE: &str = "\
vaults-setup initialize --platform ADDRESS --perps ADDRESS
      Signed by the program's upgrade authority, once. Names the platform's key, which makes
      vaults, and the perps program with collateral that every vault trades on.
vaults-setup create --number N --rule yield-lock|basket --markets MARKET:TENOR[,MARKET:TENOR]
                    --cap UNITS --min-deposit UNITS --maker ADDRESS [--period-secs N]
                    [--max-age-slots N] [--registry FILE]
      Signed by the platform. Makes a vault: its rule, the markets it trades, the most it is
      worth before it takes no more deposits, the least deposit it takes, and the maker
      whose curve it trades. yield-lock is short one market at 1x. basket is long one to
      three markets in equal parts, 1x in all. A market is named as the platform's registry
      names it (--registry, the file the publisher keeps, as `GET /perps/api/registry`
      serves it), SOL-APY-PERP:7E, or by its number and days in the perps program, 3:7.
      --period-secs is the settlement epoch (default 604800, a week from Thursday 00:00
      UTC). --max-age-slots is the oldest terms the vault is valued from, in slots (default
      0, any). Before it sends, it says what the cap buys at each market's index now, and
      refuses a cap whose position would be past what the maker takes in that market.
vaults-setup show
      What the program holds: each vault, what waits, and what it holds at the index. It
      needs no key.
  --network devnet|localnet   the cluster this is set up for. The RPC's genesis hash is checked
                              against it before anything is sent, and mainnet is never allowed.
  --program ADDRESS           the vault program (program/vaults)
  --keypair FILE              the key this step is signed with, its owner's alone to read
  The RPC's address is read from WHETHER_RPC_URL and never printed.";

/// The markets a vault trades, from `MARKET:TENOR` by the registry or `NUMBER:DAYS`.
fn markets(text: &str, registry: Option<&Registry>) -> Res<Vec<Id>> {
    let mut out: Vec<Id> = Vec::new();
    for named in text.split(',').map(str::trim) {
        let (market, tenor) = named
            .split_once(':')
            .ok_or(format!("`{named}` is not MARKET:TENOR"))?;
        let id = match (market.parse::<u16>(), tenor.parse::<u16>()) {
            (Ok(number), Ok(days)) => (number, days),
            _ => registry
                .ok_or(format!(
                    "`{named}` is a name: `--registry` says which number it has"
                ))?
                .id(&maker_state::Key::new(market, tenor))
                .ok_or(format!("the registry lists no `{named}`"))?,
        };
        if out.contains(&id) {
            return Err(format!("`{named}` is named twice"));
        }
        out.push(id);
    }
    if out.is_empty() || out.len() > MAX_MARKETS {
        return Err(format!("a vault trades one to {MAX_MARKETS} markets"));
    }
    Ok(out)
}

fn main() -> std::process::ExitCode {
    run("vaults-setup", |raw| -> Res<()> {
        let Some((command, rest)) = raw.split_first().filter(|(first, _)| *first != "--help")
        else {
            println!("{USAGE}");
            return Ok(());
        };
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend([
            "platform",
            "perps",
            "number",
            "rule",
            "markets",
            "cap",
            "min-deposit",
            "maker",
            "period-secs",
            "max-age-slots",
            "registry",
        ]);
        let args = Args::parse(rest, &options, &[])?;
        if command == "show" {
            let (mut rpc, program) = connect_to_read(&args)?;
            println!("{}", shown(&read(&mut rpc, &Vaults { id: program.id })?));
            return Ok(());
        }
        let (mut rpc, program, key) = connect(&args)?;
        let (vaults, who) = (Vaults { id: program.id }, key.pubkey());
        let step = match command.as_str() {
            "initialize" => {
                vaults.initialize(&who, &args.address("platform")?, &args.address("perps")?)
            }
            "create" => {
                let config = read(&mut rpc, &vaults)?
                    .config
                    .ok_or("the program is not initialized")?;
                let perps = Program {
                    id: Address::new_from_array(config.perps),
                };
                let snapshot = Snapshot::markets(&mut rpc, &perps)?;
                let on_perps: PerpsConfig = snapshot
                    .config
                    .ok_or("the perps program is not initialized")?;
                let registry = match args.get("registry") {
                    Some(_) => Some(Registry::load(&args.path("registry")?)?),
                    None => None,
                };
                let ids = markets(args.need("markets")?, registry.as_ref())?;
                let rule = rule_named(args.need("rule")?)?;
                if !rule.takes(ids.len()) {
                    return Err(format!(
                        "{} does not trade {} market(s)",
                        rule_name(rule),
                        ids.len()
                    ));
                }
                let number: u16 = args.number("number", 0u16)?;
                if args.get("number").is_none() {
                    return Err("`--number` is needed".into());
                }
                let (cap, min_deposit) = (args.money("cap")?, args.money("min-deposit")?);
                let maker = args.address("maker")?;
                for line in cap_fits(&snapshot, &perps, &maker, rule, cap, &ids)? {
                    println!("vaults-setup: {line}");
                }
                let mut slots = [(0u16, 0u16); MAX_MARKETS];
                slots[..ids.len()].copy_from_slice(&ids);
                let made = Made {
                    number,
                    rule: rule.code(),
                    cap,
                    period: args.number("period-secs", 604_800i64)?,
                    max_age_slots: args.number("max-age-slots", 0u64)?,
                    min_deposit,
                    maker: maker.to_bytes(),
                    count: ids.len() as u8,
                    markets: slots,
                };
                vaults.create(
                    &who,
                    &perps,
                    &Address::new_from_array(on_perps.mint),
                    &Address::new_from_array(on_perps.token_program),
                    &made,
                )
            }
            other => return Err(format!("`{other}` is not a step: see --help")),
        };
        let landed = rpc.send(&[step], &key, &[])?.ok()?;
        println!("vaults-setup: {command} landed in {}", landed.signature);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_market_is_named_by_the_registry_or_by_its_number_and_days() {
        let registry = Registry::from_json(&json!({
            "markets": {"SOL-REV-PERP": 1, "JITO-MEV-PERP": 2, "SOL-APY-PERP": 3},
            "tenors": {"7E": 7},
        }))
        .unwrap();
        assert_eq!(
            markets("SOL-APY-PERP:7E", Some(&registry)),
            Ok(vec![(3, 7)])
        );
        assert_eq!(
            markets("SOL-REV-PERP:7E, 2:7,SOL-APY-PERP:7E", Some(&registry)),
            Ok(vec![(1, 7), (2, 7), (3, 7)])
        );
        assert_eq!(markets("3:7", None), Ok(vec![(3, 7)]));
        for (text, says) in [
            ("SOL-APY-PERP:7E", "--registry"),
            ("SOL-APY-PERP", "MARKET:TENOR"),
            ("3:7,3:7", "twice"),
            ("1:7,2:7,3:7,4:7", "one to 3"),
        ] {
            let refused = markets(text, None).unwrap_err();
            assert!(refused.contains(says), "{refused}");
        }
        let unknown = markets("PUMP-FEE-PERP:7E", Some(&registry)).unwrap_err();
        assert!(unknown.contains("lists no"), "{unknown}");
    }
}
