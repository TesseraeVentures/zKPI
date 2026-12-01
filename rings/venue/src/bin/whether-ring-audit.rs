//! `whether-ring-audit`: what an auditor runs to check what a member of the weather perps ring
//! shows them (`docs/collateral_and_makers_spec.md`, sections 17.12 and 17.13).
//!
//! It reads the chain and sends nothing. It holds no key.

use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use whether_perps_ring_venue::{accounts::audit, args::Args, chain::Chain, instance::Addresses};
use whether_perps_ring_wallet::{Shown, ShownAll};

const HELP: &str = "\
whether-ring-audit: checks what a member of the weather perps ring shows an auditor, against
the chain. The ring is a test on Solana devnet or on a localnet, with test tokens. Nothing is
sent, and no key is read.

  whether-ring-audit challenge
      Prints a value for a member to sign: 32 bytes in hex, new each time. Give it to the
      member, and keep it for the check. What a member signs for one value is no answer to
      another.

  whether-ring-audit position --instance FILE --statement FILE --challenge HEX
      Checks that a member showed one position as theirs for your value HEX, and prints what
      the chain states of that position: the trade that opened it, with its terms, and where
      it stands now. FILE for --statement is what the member's wallet gave them to hand over.
      FILE for --instance is the instance's addresses, which are public.
      It fails if the statement was made for another value, if the member's key did not sign
      it, or if the chain holds no such position.

  whether-ring-audit account --instance FILE --statement FILE --challenge HEX
      Checks that a member showed their account for your value HEX, and prints every position
      on its list, each as the chain states it. These are all the member's positions under
      that address: a position cannot be opened without going onto the list, and leaves it
      only when the member closes or claims it. The account's balance is not shown to you.
      It fails if the statement was made for another value, if the member's key did not sign
      it, if its proof does not hold, if the proof's roots are not ones the pool's tree holds
      now, or if the account has been spent since, which means the member has made a
      transaction and the list may be from before it. Check a statement soon after it is
      made: the tree holds its last 500 roots.
      The statement gives you the account note's nullifier. With it you can tell when that
      note is next spent. The member was told so.

The RPC and the pool's indexer are read from WHETHER_RPC_URL and WHETHER_INDEXER_URL. Use ones
you trust: what is printed is what they say the chain holds.
";

fn challenge() -> Result<()> {
    println!("{}", hex::encode(spr_keypair::random_blinding()));
    Ok(())
}

fn position(raw: &[String]) -> Result<()> {
    let args = Args::parse(raw, &["instance", "statement", "challenge"], &[])?;
    let addresses = Addresses::read(&args.path("instance")?)?;
    let statement = args.path("statement")?;
    let text = std::fs::read(&statement).with_context(|| format!("{}", statement.display()))?;
    let shown: Shown = serde_json::from_slice(&text).with_context(|| {
        format!(
            "{} is not what a wallet gives a member to hand over",
            statement.display()
        )
    })?;
    let chain = Chain::from_environment(&addresses.network)?;
    let told = audit::position(&chain, &addresses, &shown, args.need("challenge")?)?;
    println!("{}", serde_json::to_string_pretty(&told)?);
    Ok(())
}

fn account(raw: &[String]) -> Result<()> {
    let args = Args::parse(raw, &["instance", "statement", "challenge"], &[])?;
    let addresses = Addresses::read(&args.path("instance")?)?;
    let statement = args.path("statement")?;
    let text = std::fs::read(&statement).with_context(|| format!("{}", statement.display()))?;
    let shown: ShownAll = serde_json::from_slice(&text).with_context(|| {
        format!(
            "{} is not what a wallet gives a member to show their account",
            statement.display()
        )
    })?;
    let chain = Chain::from_environment(&addresses.network)?;
    let told = audit::account(&chain, &addresses, &shown, args.need("challenge")?)?;
    println!("{}", serde_json::to_string_pretty(&told)?);
    Ok(())
}

fn run() -> Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = raw.split_first() else {
        print!("{HELP}");
        return Ok(());
    };
    match command.as_str() {
        "challenge" => challenge(),
        "position" => position(rest),
        "account" => account(rest),
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        other => bail!("there is no command `{other}`. Run `whether-ring-audit help`."),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("whether-ring-audit: {error:#}");
            ExitCode::FAILURE
        }
    }
}
