//! The steps taken once, by whoever holds the key for each: initialize the program, admit a
//! maker, fund its pool, fund the insurance fund, and open a maker's vault. On devnet these
//! are Ben's to send.

use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::cli::{
    connect, connect_to_read, run, Args, CHAIN_OPTIONS, CHAIN_USAGE,
};
use whether_perps_services::client::{Program, Snapshot};
use whether_perps_services::rpc::Rpc;
use whether_perps_services::vault;
use whether_perps_services::Res;

const USAGE: &str = "\
perps-setup initialize --platform ADDRESS --mint ADDRESS --fund-target UNITS --fund-share SHARE
      Signed by the program's upgrade authority. Names the platform's key and the mint, and
      makes the insurance fund and the treasury. --fund-share is the fund's share of the taker
      fee, from 0 to 1, taken while the fund is below --fund-target.
perps-setup admit --maker ADDRESS [--remove]
      Signed by the platform. Admits a maker and makes its pool and its margin vault. With
      --remove, takes its admission away: its markets then fill only what reduces its
      exposure (docs/incident_playbook.md, section 3.7).
perps-setup fund-pool --maker ADDRESS --from TOKEN_ACCOUNT --amount UNITS
      Signed by the holder of TOKEN_ACCOUNT. Pays into a maker's pool.
perps-setup fund-insurance --from TOKEN_ACCOUNT --amount UNITS
      Signed by the holder of TOKEN_ACCOUNT. Pays into the insurance fund.
perps-setup set-fund --fund-target UNITS --fund-share SHARE [--fund-share-above SHARE]
      Signed by the platform. Sets the insurance fund's target and its share of the taker fee
      below the target, and from the target up (nothing unless given). It moves no money. The
      publisher does this itself where the platform's numbers name the fund, with a target
      that follows open interest: this is for setting it by hand.
perps-setup vault-bounds --vault FILE
      Signed by the platform. Sets what every maker's vault is held to, from the `bounds` of
      FILE (vault.example.json): the least wait between a request and its claim, the most of
      a gain a tier may leave its depositor, the longest lockup, and whether a vault must
      keep a list of depositors.
perps-setup open-vault
      Signed by a maker. Opens a vault on its pool: grows the maker's account to keep what its
      traders are up, and makes the vault, the account deposits wait in and the maker's own
      receipt. Takes no deposit yet.
perps-setup count-markets [--restart]
      Signed by the maker. Brings every market the maker had when it opened its vault into
      its running total, in order, with the positions open in each: as many transactions as
      that takes, one after another. It may be run again after a stop, and goes on from where
      the chain says the count is. --restart begins it again, while no share is in issue.
perps-setup set-tiers --vault FILE [--close]
      Signed by the maker. Sets its vault's tiers, wait and list from the `vault` of FILE and
      opens it to deposits, or with --close closes it. The first time it opens, the pool as it
      stands becomes the maker's shares.
perps-setup admit-depositor --maker ADDRESS --depositor ADDRESS [--remove]
      Signed by the platform. Puts a depositor on a maker's list, or with --remove takes them
      off it.
perps-setup withdraw-shares --maker ADDRESS --tier N|own --shares N|all
      Signed by the holder of the receipt. Asks to sell shares of a maker's vault back: those
      in tier N, or with `own` the maker's own. They are sold when the request is claimed.
perps-setup claim --maker ADDRESS --depositor ADDRESS --tier N|own
      Signed by anyone. Carries out the request that waits on a receipt once its wait is over,
      paying the receipt's own depositor. The keeper does this too.
perps-setup attestation --builds FILE --attester FILE --caps JUMP,SPREAD,STALE --epoch-slots N
                        [--required]
      Signed by the platform. Sets what an attested quoting key is held to (docs/zk_tee.md):
      the approved builds' root from FILE (zktee builds), the attester's public key from FILE
      (zktee keygen's .pub.json), the caps on a key's bounds, and the longest an epoch may run.
      With --required, every maker's quoting key must be attested, and a plain one is refused.
      On the devnet test the attester is a test key Ben makes, not Intel's or AMD's.
perps-setup show
      What the program holds: its platform, its mint, and how many of each account, and each
      vault. It signs nothing and takes no --keypair.";

fn main() -> std::process::ExitCode {
    run("perps-setup", |raw| -> Res<()> {
        let Some((command, rest)) = raw.split_first().filter(|(first, _)| *first != "--help")
        else {
            println!("{USAGE}\n{CHAIN_USAGE}");
            return Ok(());
        };
        let mut options = CHAIN_OPTIONS.to_vec();
        options.extend([
            "platform",
            "mint",
            "fund-target",
            "fund-share",
            "fund-share-above",
            "maker",
            "from",
            "amount",
            "vault",
            "depositor",
            "tier",
            "shares",
            "builds",
            "attester",
            "caps",
            "epoch-slots",
        ]);
        let args = Args::parse(rest, &options, &["restart", "close", "remove", "required"])?;
        if command == "show" {
            let (mut rpc, program) = connect_to_read(&args)?;
            println!("{}", shown(&Snapshot::whole(&mut rpc, &program)?));
            return Ok(());
        }
        let (mut rpc, program, key) = connect(&args)?;
        let who = key.pubkey();
        if command == "count-markets" {
            return count_markets(&mut rpc, &program, &key, args.has("restart"));
        }
        let config = Snapshot::config_of(&mut rpc, &program)?;
        let held = || config.ok_or("the program is not initialized".to_string());
        let instruction = match command.as_str() {
            "initialize" => {
                if config.is_some() {
                    return Err("the program is already initialized".into());
                }
                let share: f64 = args.number("fund-share", 0.2)?;
                if !(0.0..=1.0).contains(&share) {
                    return Err("`--fund-share` is from 0 to 1".into());
                }
                program.initialize(
                    &who,
                    &args.address("platform")?,
                    &args.address("mint")?,
                    &TOKEN_PROGRAM_ID,
                    args.money("fund-target")?,
                    (share * 1_000.0).round() as i64,
                )
            }
            "admit" => {
                let config = held()?;
                program.admit_maker(
                    &who,
                    &args.address("maker")?,
                    !args.has("remove"),
                    &solana_address::Address::new_from_array(config.mint),
                    &solana_address::Address::new_from_array(config.token_program),
                )
            }
            "fund-pool" => program.fund_pool(
                &who,
                &args.address("maker")?,
                &args.address("from")?,
                &solana_address::Address::new_from_array(held()?.token_program),
                args.money("amount")?,
            ),
            "fund-insurance" => program.fund_insurance(
                &who,
                &args.address("from")?,
                &solana_address::Address::new_from_array(held()?.token_program),
                args.money("amount")?,
            ),
            "set-fund" => {
                held()?;
                let share = |name: &str, default: f64| -> Res<i64> {
                    let share: f64 = args.number(name, default)?;
                    if !(0.0..=1.0).contains(&share) {
                        return Err(format!("`--{name}` is from 0 to 1"));
                    }
                    Ok((share * 1_000.0).round() as i64)
                };
                args.need("fund-share")?;
                program.set_fund(
                    &who,
                    args.money("fund-target")?,
                    share("fund-share", 0.0)?,
                    share("fund-share-above", 0.0)?,
                )
            }
            "attestation" => {
                held()?;
                let read = |name: &str| -> Res<serde_json::Value> {
                    let path = args.path(name)?;
                    let bytes =
                        std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
                };
                let epoch: u64 = args.number("epoch-slots", 0u64)?;
                if epoch == 0 {
                    return Err("give --epoch-slots N".into());
                }
                let settings = whether_perps_services::desk::attestation_settings(
                    &read("builds")?,
                    &read("attester")?,
                    &whether_perps_services::desk::bounds_of(args.need("caps")?)?,
                    epoch,
                    args.has("required"),
                )?;
                program.set_attestation(&who, &settings)
            }
            "vault-bounds" => {
                held()?;
                let b = vault::Settings::load(&args.path("vault")?)?.bounds;
                program.set_vault_bounds(
                    &who,
                    b.min_wait,
                    b.max_share,
                    b.max_lockup,
                    b.list_required,
                )
            }
            "open-vault" => {
                let config = held()?;
                program.open_vault(
                    &who,
                    &Address::new_from_array(config.mint),
                    &Address::new_from_array(config.token_program),
                )
            }
            "set-tiers" => {
                held()?;
                let v = vault::Settings::load(&args.path("vault")?)?.vault;
                program.set_tiers(&who, !args.has("close"), v.listed, v.wait, &v.tiers)
            }
            "admit-depositor" => {
                held()?;
                program.admit_depositor(
                    &who,
                    &args.address("maker")?,
                    &args.address("depositor")?,
                    !args.has("remove"),
                )
            }
            "withdraw-shares" => {
                let maker = args.address("maker")?;
                let tier = tier_of(&args)?;
                let snapshot = Snapshot::whole(&mut rpc, &program)?;
                let held = snapshot
                    .receipts
                    .iter()
                    .find(|r| {
                        r.maker == maker.to_bytes()
                            && r.depositor == who.to_bytes()
                            && r.tier == tier
                    })
                    .ok_or("this key holds no receipt in that tier")?;
                let shares = match args.need("shares")? {
                    "all" => held.shares,
                    text => text
                        .parse()
                        .map_err(|_| format!("`--shares {text}` is not a number of shares"))?,
                };
                program.withdraw(&who, &maker, tier, shares)
            }
            "claim" => {
                let config = held()?;
                let (maker, depositor) = (args.address("maker")?, args.address("depositor")?);
                let tokens = rpc
                    .token_accounts(&depositor, &Address::new_from_array(config.mint))?
                    .into_iter()
                    .next()
                    .ok_or("the depositor has no token account to be paid into")?;
                program.claim(
                    &maker,
                    &depositor,
                    tier_of(&args)?,
                    &tokens,
                    &Address::new_from_array(config.token_program),
                )
            }
            other => return Err(format!("`{other}` is not a step: see --help")),
        };
        let landed = rpc.send(&[instruction], &key, &[])?.ok()?;
        println!(
            "perps-setup: {command} landed in slot {} ({})",
            landed.slot, landed.signature
        );
        Ok(())
    })
}

/// `--tier`: a tier's number, or `own` for the maker's own shares.
fn tier_of(args: &Args) -> Res<u8> {
    match args.need("tier")? {
        "own" => Ok(whether_perps_collateral::state::MAKER_TIER),
        text => text
            .parse::<u8>()
            .ok()
            .filter(|tier| (*tier as usize) < whether_perps_collateral::state::MAX_TIERS)
            .ok_or(format!("`--tier {text}` is not one of a vault's tiers")),
    }
}

/// Sends the maker's CountMarkets one transaction after another, from where the chain says its
/// count is. Each depends on the one before, so each is waited for.
fn count_markets(rpc: &mut Rpc, program: &Program, key: &Keypair, restart: bool) -> Res<()> {
    let who = key.pubkey();
    let mut snapshot = Snapshot::whole(rpc, program)?;
    if restart {
        let maker = snapshot.maker_of(&who).ok_or("the maker has no account")?;
        let mut tracking = maker.tracking.ok_or("the maker has not opened its vault")?;
        tracking.cursor = [0u8; 32];
        tracking.counted = 0;
        let mut maker = *maker;
        maker.tracking = Some(tracking);
        // counted from nothing: every market is due
        snapshot.makers.retain(|m| m.key != who.to_bytes());
        snapshot.makers.push(maker);
    }
    let due = snapshot.counts_due(program, &who)?;
    let instructions = vault::count_instructions(program, &who, &due, restart)?;
    let total = instructions.len();
    for (at, instruction) in instructions.into_iter().enumerate() {
        let landed = rpc.send(&[instruction], key, &[])?.ok()?;
        println!(
            "perps-setup: count {} of {total} landed in slot {} ({})",
            at + 1,
            landed.slot,
            landed.signature
        );
    }
    let maker = Snapshot::whole(rpc, program)?
        .maker_of(&who)
        .copied()
        .ok_or("the maker has no account")?;
    let counted = maker.tracking.map_or(0, |tracking| tracking.counted);
    println!(
        "perps-setup: {counted} of the maker's {} markets are counted{}",
        maker.markets,
        if maker.counted() {
            ": deposits can open"
        } else {
            ""
        }
    );
    Ok(())
}

/// What `show` prints of the program's accounts.
fn shown(all: &Snapshot) -> String {
    let address = solana_address::Address::new_from_array;
    let head = match &all.config {
        None => "not initialized".to_string(),
        Some(config) => format!(
            "platform {}, mint {}, admission {}\nthe insurance fund: target {:.6}, its share of \
             the fee {} below the target and {} from it up; open interest holds {:.6} at \
             maintenance",
            address(config.platform),
            address(config.mint),
            if config.admission_open {
                "open"
            } else {
                "closed"
            },
            config.fund_target as f64 / 1e6,
            config.fund_share as f64 / 1_000.0,
            config.fund_share_above as f64 / 1_000.0,
            all.open_maintenance().unwrap_or(0) as f64 / 1e6,
        ),
    };
    let mut out = format!(
        "{head}\n{} markets and tenors, {} makers, {} maker markets, {} positions",
        all.terms.len(),
        all.makers.len(),
        all.markets.len(),
        all.positions.iter().filter(|p| p.lots != 0).count()
    );
    if let Some(b) = &all.bounds {
        out.push_str(&format!(
            "\nvault bounds: a wait of at least {} s, at most {} of a gain to a depositor, a \
             lockup of at most {} days, a list {}",
            b.min_wait,
            b.max_share as f64 / 1_000.0,
            b.max_lockup / 86_400,
            if b.list_required {
                "required"
            } else {
                "not required"
            }
        ));
    }
    for v in &all.vaults {
        let maker = all.maker_of(&address(v.maker));
        out.push_str(&format!(
            "\nthe vault of {}: deposits {}, {} shares in issue, a wait of {} s, {} of {} \
             markets counted, {} tier(s), {} receipt(s)",
            address(v.maker),
            if v.open { "open" } else { "closed" },
            v.total_shares,
            v.wait,
            maker
                .and_then(|m| m.tracking)
                .map_or(0, |tracking| tracking.counted),
            maker.map_or(0, |m| m.markets),
            v.count,
            all.receipts.iter().filter(|r| r.maker == v.maker).count()
        ));
    }
    out
}
