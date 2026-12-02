//! `whether-ring-setup`: the ring beside the perps program with collateral, on Solana devnet or
//! on a localnet.
//!
//! It makes no key and keeps none. `setup` signs with the key files Ben names, shows each step
//! before it sends, and sends nothing he has not said yes to. `ids`, `listing` and `status` use
//! no key.

use std::io::{BufRead, Write};
use std::path::Path;
use std::process::ExitCode;
use std::str::FromStr;

use anyhow::{anyhow, bail, ensure, Context, Result};
use solana_pubkey::Pubkey;
use solana_signer::Signer;
use whether_perps_ring_sdk as sdk;
use whether_perps_ring_venue::{
    accounts::{
        listing::{Listing, Offer},
        setup::{self, Setup, Signers, Step},
    },
    args::Args,
    chain::Chain,
    instance::{Addresses, DEVNET},
    keys,
    token::token_account,
};

const HELP: &str = "\
whether-ring-setup: the weather perps ring beside the perps program with collateral, on Solana
devnet or on a localnet. It never runs on mainnet: the cluster is checked by its genesis hash
before anything is sent.

  whether-ring-setup ids --ring ADDRESS [--out FILE]
      Writes the file the ring program's devnet build includes: the program's address and the
      authority's owner hash that follows from it. ADDRESS is the public address of the key
      the ring program will be deployed at. No key is read and nothing is sent. FILE defaults
      to rings/deployments/devnet/deployment.rs under the folder this is run from.

  whether-ring-setup listing --registry FILE --markets NAME,NAME|all --tenors TENOR,TENOR|all
                             --out FILE [--network solana-devnet] [--allowance PRICE]
                             [--quote-seconds N] [--max-order-lots LOTS] [--faucet USDC]
                             [--faucet-hours N] [--relayer-float USDC]
      Writes the ring's listing with the numbers the platform's registry gives each market
      and the days it gives each tenor. The registry is the file the perps program's
      publisher writes. A market or a tenor it does not hold is refused. `all` is every
      market, or every tenor, the registry holds. FILE is not
      written over: remove it first to write it again. No key is read and nothing is sent.
      Left out, the allowance is 0.010000, a quote lasts 90 seconds, the largest order is
      25.000 lots, the faucet gives 500.000000 once in 24 hours, and the relayer's float is
      100000.000000.

  whether-ring-setup setup --listing FILE --perps-program ADDRESS --maker ADDRESS
                           --relayer ADDRESS --deployer KEYFILE --platform KEYFILE
                           --out FILE [--yes]
      Comes after `perps-setup initialize` and `perps-setup admit`, and after the ring program
      is deployed. The pool takes the perps program's mint, the ring is registered for that
      program and mint, the ring's till is made, the platform lets the ring trade for members,
      and the relayer gets a token account and, where the deployer may mint, test USDC. Each
      step reads the chain first, so it can be run again and sends only what is missing. Every
      step is shown before it is sent and waits for a typed yes (--yes answers for a localnet
      test). --maker is the maker whose curve the ring trades on. KEYFILE is a solana-keygen
      file only its owner can read: the deployer is the ring program's upgrade authority and
      pays for the accounts, the platform is the perps program's. The RPC's address is read
      from WHETHER_RPC_URL. When every step is done the instance's addresses are written to
      --out.

  whether-ring-setup status --listing FILE --instance FILE [--registry FILE]
      What the chain holds for the instance: the perps program and the ring beside it, each
      listed market's terms and the maker's curve in it, the till and the relayer. With
      --registry, the platform's list of market numbers as its publisher writes it, the
      listing is held to it first. Reads only.

  whether-ring-setup set-kpi --kpi-program ADDRESS --deployer KEYFILE [--network solana-devnet]
      Registers `program/kpi` on the privacy ring (`SetKpi`, tag 15) so shielded accounts can
      enter, claim and refund KPI contracts through CPI. Signed by the ring program's upgrade
      authority.
";

fn address(text: &str, what: &str) -> Result<Pubkey> {
    Pubkey::from_str(text).map_err(|_| anyhow!("{what} `{text}` is not an address"))
}

fn ids(raw: &[String]) -> Result<()> {
    let args = Args::parse(raw, &["ring", "out"], &[])?;
    let ring = address(args.need("ring")?, "--ring")?;
    let out = args
        .get("out")
        .map(Path::new)
        .unwrap_or(Path::new("rings/deployments/devnet/deployment.rs"));
    let source = sdk::deployment_source(&ring)?;
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("{}", parent.display()))?;
    }
    std::fs::write(out, source).with_context(|| format!("{}", out.display()))?;
    println!("wrote {}", out.display());
    println!("  the ring program:      {ring}");
    println!("  its authority:         {}", sdk::authority_pda_of(&ring));
    println!(
        "  the authority's owner: {}",
        hex::encode(sdk::authority_owner_of(&ring)?)
    );
    println!("Build the ring program for devnet now, and deploy it at that address.");
    Ok(())
}

fn listing(raw: &[String]) -> Result<()> {
    let args = Args::parse(
        raw,
        &[
            "registry",
            "markets",
            "tenors",
            "out",
            "network",
            "allowance",
            "quote-seconds",
            "max-order-lots",
            "faucet",
            "faucet-hours",
            "relayer-float",
        ],
        &[],
    )?;
    let registry_path = args.path("registry")?;
    let out = args.path("out")?;
    ensure!(
        !out.exists(),
        "{} is there already: remove it first to write it again",
        out.display()
    );
    let bytes = std::fs::read(&registry_path).with_context(|| format!("{}", registry_path.display()))?;
    let registry: serde_json::Value =
        serde_json::from_slice(&bytes).with_context(|| format!("{}", registry_path.display()))?;
    // `all` is every market, or every tenor, the registry holds
    let names = |name: &str| -> Result<Vec<String>> {
        let given = args.need(name)?.trim();
        if given == "all" {
            return Listing::all_of(&registry, name);
        }
        Ok(given
            .split(',')
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .map(str::to_string)
            .collect())
    };
    let (markets, tenors) = (names("markets")?, names("tenors")?);
    fn plain(list: &[String]) -> Vec<&str> {
        list.iter().map(String::as_str).collect()
    }
    let whole = |name: &str, default: u64| -> Result<u64> {
        args.get(name).map_or(Ok(default), |text| {
            text.parse().map_err(|_| anyhow!("--{name} is a whole number"))
        })
    };
    let mut offer = Offer::default();
    if let Some(allowance) = args.get("allowance") {
        offer.allowance = allowance.to_string();
    }
    if let Some(lots) = args.get("max-order-lots") {
        offer.max_order_lots = lots.to_string();
    }
    if let Some(amount) = args.get("faucet") {
        offer.faucet.amount = amount.to_string();
    }
    if let Some(float) = args.get("relayer-float") {
        offer.relayer_float = float.to_string();
    }
    offer.quote_seconds = whole("quote-seconds", offer.quote_seconds)?;
    offer.faucet.per_address_hours = whole("faucet-hours", offer.faucet.per_address_hours)?;
    let made = Listing::from_registry(
        args.get("network").unwrap_or(DEVNET),
        &registry,
        &plain(&markets),
        &plain(&tenors),
        offer,
    )
    .with_context(|| format!("{}", registry_path.display()))?;
    made.write(&out)?;
    println!("wrote {}", out.display());
    let keys = made.keys();
    // a listing of everything is hundreds of lines: its markets are said once each
    if keys.len() > 60 {
        for market in &made.markets {
            println!("  {}: market {}", market.name, market.number);
        }
        let tenors: Vec<String> = made
            .tenors
            .iter()
            .map(|(tenor, days)| format!("{tenor} ({days} days)"))
            .collect();
        println!("  each at {}", tenors.join(", "));
    } else {
        for (name, tenor, number, days) in &keys {
            println!("  {name} {tenor}: market {number} at {days} days");
        }
    }
    println!(
        "{} markets at {} tenors: {} in all.",
        made.markets.len(),
        made.tenors.len(),
        keys.len()
    );
    println!("The numbers are the registry's. Read the file, commit it, and run `whether-ring-setup setup` on it.");
    Ok(())
}

fn show(step: &Step) {
    let state = if step.done() {
        "done".to_string()
    } else {
        format!(
            "{} transaction(s), signed by {}",
            step.transactions.len(),
            step.role.name()
        )
    };
    println!("{}: {state}", step.title);
    for line in &step.detail {
        println!("    {line}");
    }
}

fn typed_yes(question: &str) -> Result<bool> {
    print!("{question} Type yes to send: ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(answer.trim() == "yes")
}

fn set_up(raw: &[String]) -> Result<()> {
    let args = Args::parse(
        raw,
        &[
            "listing",
            "perps-program",
            "maker",
            "relayer",
            "deployer",
            "platform",
            "out",
        ],
        &["yes"],
    )?;
    let listing = Listing::read(&args.path("listing")?)?;
    let out = args.path("out")?;
    let deployer = keys::signing_key(&args.path("deployer")?)?;
    let platform = keys::signing_key(&args.path("platform")?)?;
    let chain = Chain::from_environment(&listing.network)?;
    let setup = Setup {
        chain: &chain,
        listing: &listing,
        perps_program: address(args.need("perps-program")?, "--perps-program")?,
        deployer: deployer.pubkey(),
        platform: platform.pubkey(),
        maker: address(args.need("maker")?, "--maker")?,
        relayer: address(args.need("relayer")?, "--relayer")?,
    };
    println!("The instance is on {} (genesis {}).", listing.network, chain.genesis);
    println!(
        "The listing names {} markets and tenors. The tokens are test tokens.\n",
        listing.keys().len()
    );
    for step in setup.steps()? {
        show(&step);
    }
    println!();
    let assume_yes = args.has("yes");
    ensure!(
        !(assume_yes && listing.network == DEVNET),
        "--yes is for a localnet test. On devnet each step waits for a typed yes."
    );
    let network = listing.network.clone();
    let mut approve = |step: &Step| -> Result<bool> {
        show(step);
        if assume_yes {
            return Ok(true);
        }
        typed_yes(&format!("Send this to {network}?"))
    };
    let signers = Signers {
        deployer: &deployer,
        platform: &platform,
    };
    match setup::run(&setup, &signers, &mut approve, &mut |line| println!("{line}"))? {
        Some(addresses) => {
            addresses.write(&out)?;
            println!(
                "\nEvery step is done. The instance's addresses are in {}.",
                out.display()
            );
            let relayer_sol = chain.lamports(&setup.relayer)?;
            if relayer_sol < 500_000_000 {
                println!(
                    "The relayer {} holds {relayer_sol} lamports. It pays for members' transactions: send it 1 SOL.",
                    setup.relayer
                );
            }
            let float = chain
                .token_balance(&token_account(&setup.relayer, &addresses.usdc_mint()))?
                .unwrap_or(0);
            if float < listing.faucet_amount()? {
                println!(
                    "The relayer holds {float} raw test USDC, less than one faucet grant. The faucet gives \
                     nothing until it holds more."
                );
            }
        }
        None => println!("\nStopped at a step that was not approved. Nothing more was sent."),
    }
    Ok(())
}

fn status(raw: &[String]) -> Result<()> {
    let args = Args::parse(raw, &["listing", "instance", "registry"], &[])?;
    let listing = Listing::read(&args.path("listing")?)?;
    let addresses = Addresses::read(&args.path("instance")?)?;
    let registry = match args.get("registry") {
        Some(path) => {
            let bytes = std::fs::read(path).with_context(|| path.to_string())?;
            Some(serde_json::from_slice::<serde_json::Value>(&bytes).with_context(|| path.to_string())?)
        }
        None => None,
    };
    let chain = Chain::from_environment(&listing.network)?;
    for line in setup::status(&chain, &listing, &addresses, registry.as_ref())? {
        println!("{line}");
    }
    Ok(())
}

fn set_kpi(raw: &[String]) -> Result<()> {
    let args = Args::parse(raw, &["kpi-program", "deployer", "network"], &[])?;
    let network = args.get("network").unwrap_or(DEVNET);
    let kpi_program = address(args.need("kpi-program")?, "--kpi-program")?;
    let deployer = keys::signing_key(&args.path("deployer")?)?;
    let chain = Chain::from_environment(network)?;
    let cfg_pda = sdk::kpi_config_pda();
    if let Some(data) = chain.account(&cfg_pda)? {
        if data.len() == 40 && data[0] == 4 && data[1] == 1 {
            let mut raw_key = [0u8; 32];
            raw_key.copy_from_slice(&data[8..40]);
            let current = Pubkey::new_from_array(raw_key);
            if current == kpi_program {
                println!("kpi_config {cfg_pda} already points to {kpi_program}");
                return Ok(());
            }
        }
    }
    let ix = sdk::set_kpi_ix(deployer.pubkey(), kpi_program);
    let sig = chain.send(&[ix], &deployer, &[&deployer])?;
    println!("set-kpi landed in {sig}");
    println!("  ring program:  {}", sdk::program_id());
    println!("  kpi_config:    {cfg_pda}");
    println!("  kpi_program:   {kpi_program}");
    Ok(())
}

fn run() -> Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = raw.split_first() else {
        print!("{HELP}");
        return Ok(());
    };
    match command.as_str() {
        "ids" => ids(rest),
        "listing" => listing(rest),
        "setup" => set_up(rest),
        "status" => status(rest),
        "set-kpi" => set_kpi(rest),
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        other => bail!("there is no command `{other}`. Run `whether-ring-setup help`."),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("whether-ring-setup: {error:#}");
            ExitCode::FAILURE
        }
    }
}
