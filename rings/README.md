# The weather perps ring

The markets of the perps program with collateral (`../program/collateral`), traded from inside
Helius's shielded pool on Solana (Solana Privacy Rings, the Solana Privacy Program, SPP) by
members the chain is never told about. The ring program is a custom ring of the pool: its notes
carry the program's id and move only when it signs. The perps program runs the approved
collateral rules for each position, and the ring names the position without naming its member.
The rules are in `docs/collateral_and_makers_spec.md`: sections 14 and 16 are the design Ben
approved on 22 November 2026, and section 15 says what is built.

The default build runs on a localnet, with verifying keys that are insecure test keys: anyone
can forge proofs they accept. A second build is for a test instance on Solana devnet, with test
tokens only, from an address and proof keys Ben makes (see "A devnet build" below). Nothing here
is deployed, and nothing is for mainnet.

| Path | What it is |
|---|---|
| `program/` | `whether_perps_ring`, a pinocchio custom ring of SPP: Initialize, Shield, a member's account note (Open, Fund, Withdraw), OpenPosition, AdjustMargin and ClosePosition, which open a position from it, move its margin and close it back into it, Liquidate for a keeper, Reduce for a winner closed against a short pool, and Claim for what either leaves the member (`src/lib.rs` has the design) |
| `prover/circuits/` | the ten circuits in gnark on Helius's `gnarksdk`: open, fund and withdraw for the account note, open_position, margin and close_position for a position held from it, liquidate, end and claim for a keeper's ending of a position and what it leaves, and audit, which shows an account note to an auditor and which no instruction checks; `cmd/constraints` prints their sizes |
| `prover/` | their witnesses by gnark name and the native prover (Helius's gnark FFI bridge); `whether-perps-ring-prover-setup` makes keys |
| `sdk/` | the ring, the authority's identity in it, the notes and their tags, the rules' amounts, the quote a trade must match, the instructions, the witnesses, and the perps program with collateral from a client's side (`src/collateral.rs`) |
| `wallet/` | a member's wallet: a seed, the account note and the positions it gives, and the requests it signs. It carries no prover and reads no chain. The same code builds for a browser (`build-browser.sh`, `browser/`) |
| `venue/` | what the house runs: `whether-ring-setup` (the ring's set-up beside the perps program, its status, the listing written from the publisher's registry, and the address file of a devnet build) and `whether-ring-venue` (the calls a member's wallet makes, and the keeper of the ring's positions). And what an auditor runs: `whether-ring-audit`, which checks a position or a whole account a member shows them against the chain, with no key |
| `deployments/devnet/` | what a devnet build is made from, once Ben has made it (`deployments/devnet/README.md`) |
| `test/` | the circuits on their own (`tests/account_circuits.rs`), a wallet's requests against them (`tests/wallet_circuits.rs`), and three localnet runs: a member's account note (`tests/account.rs`), positions against the perps program with collateral (`tests/position.rs`), and the set-up, the service and the two programs (`tests/account_venue.rs`) |

## What is here and what is not

The instance for devnet is prepared and not deployed: `../deploy/ring` has the host's two
units and the scripts that build and install them, and `../docs/ring_devnet.md` is the order
of Ben's steps (section 15.16 of the specification). Nothing has been sent to devnet. The first
ring's devnet instance, with its own runbook, is on `claude/devnet`.

Package 5 of the specification is the ring on the approved rules. Its program, circuits, wallet,
service, keeper and set-up are built and pass on a localnet. The first ring is gone. It ran a
minimal rule of its own on plain notes against the first perps program (`../program/solana`),
and its Transfer forwarded a member's own transaction with no proof of the ring's, through which
a member could have written themselves a second account note. The ring program now forwards no
transaction without a proof of its own, and refuses the first ring's four instructions
(section 15.14 of the specification).

One thing was not settled, which section 15.18 of the specification sets out: a
member who sends their own transaction, without the ring service, could open a position whose
note no keeper can open, and so one that is never liquidated. Section 17 is the design that
settles it, and section 15.9 with it. Ben approved it on 23 November 2026. Its first step is
built: every instruction that writes a position's note or a settlement note states the note
whole, and its proof holds the statement to the note. So is its second: a service that starts
with no journal reads its book from the ring program's instructions, with no key, and a note's
ciphertext no longer carries its opening. And its third: before each pass of its keeper the
running service reads the chain and takes into its book what others did. The text of the
three proofs for an auditor is section 17.12, which Ben approved. All three are built. A
wallet shows one position to an auditor (`show_position`), and `whether-ring-audit position`
checks it and reads the position from the chain. A wallet shows its whole account
(`ask_account`, then `shown_account` on the service's answer), and `whether-ring-audit account`
checks it and reads every position on its list. The auditor is given the account note's
nullifier, which Ben decided on 24 November 2026 (section 17.13): with it they can tell when
the member next uses the account. Section 17.15 says what was tried.

## Setup

Helius's pieces live outside the repo, in `~/.local/share/whether-zolana`:

1. **Toolchains.** Go 1.27.3 (`GOTOOLCHAIN=go1.27.3`), Rust 1.98.1 (`rust-toolchain.toml`),
   cargo-build-sbf 4.0.0 with platform-tools v1.54 for the ring program and v1.53 for the perps
   program.
2. **The localnet's binaries.** `run-tests.sh` downloads Helius's `cli-v0.10.0` release, checks it
   against the release's SHA-256 sums, and lets the CLI fetch and check what it pins: surfpool,
   the Photon indexer, the prover server and the pool program. The prover fetches the ring rails'
   proving keys from Helius's key CDN on first use, about 215 MB.

Never run Helius's own `run-release-tests.sh` as it is: it links a Solana toolchain into rustup.

## Build and test

```bash
../program/build-sbf.sh        # the perps programs: ../program/target/deploy/*.so
./build-sbf.sh                 # the ring program: target/deploy/whether_perps_ring.so
for c in open fund withdraw open_position close_position margin liquidate end claim audit; do
  cargo run --release -p whether-perps-ring-prover --bin whether-perps-ring-prover-setup -- \
    $c build/gnark/$c --rust-vk program/src/verifying_keys/$c.rs --insecure-test-keys
done
./run-tests.sh
```

`CARGO_BUILD_SBF` names cargo-build-sbf when it is not on `PATH`
(`$HOME/.local/share/whether-solana/bin/cargo-build-sbf` on Ben's Mac). The key setup is
reproducible: it writes the same keys the committed verifying keys came from, so the ring program
needs no rebuild after it.

`run-tests.sh` runs the host tests, the circuits on their own, the wallet built for a browser,
then three localnet runs: a member's account note, positions opened from it, and the ring
service. Each localnet is surfpool,
Photon and the prover through Helius's CLI, the pool program, and the perps program with
collateral and the ring program as upgradeable programs. It writes `build/account.json`,
`build/position.json` and `build/constraints.json`. `TESTS` names the parts to run:
`TESTS="host service" ./run-tests.sh`.

The service's run (`test/tests/account_venue.rs`) starts with the ring's set-up, by the code
`whether-ring-setup` runs, beside a perps program with collateral set up as `program/services`
leaves it. Then a member's wallet goes through the ring service: test USDC, an account, a trade,
margin moved, a close at a profit and one at a loss, a position the service's keeper liquidates
in parts, and a winner it closes against a short pool, each claimed. It ends with the two
programs as their own processes: the set-up tool finds nothing left to send, and
`whether-ring-venue` takes a trade over HTTP and liquidates it with its own keeper on its timer.
An auditor's program, `whether-ring-audit`, runs as a third: it checks one position and then
the whole account a member shows it, reads what the keeper left, and refuses a statement of
the account once the member has used the account again.

The wallet for a browser, and its tests under Node with no packages, which `run-tests.sh` runs
as its `browser` part:

```bash
cd wallet && ./build-browser.sh && node --test browser/test/
```

It needs the `wasm32-unknown-unknown` target of the workspace's toolchain. The build is three
files in `wallet/build/browser`, which `whether-ring-venue --wallet-dir` serves under `wallet/`:
the script a page imports (`browser/ring-wallet.js`), wasm-bindgen's loader and the module.
`wallet/tests/browser_fixture.rs` keeps `browser/test/fixture.json` true to the native build, so
the two builds are known to derive the same keys and secrets, to work out the same amounts, and
to show a page the same.

The screen itself is `../site/devnet/`. To try it in a browser on this machine, with nothing on
any network:

```bash
./run-demo.sh        # then open http://127.0.0.1:3190/devnet/
```

That is the service's localnet run left up at its end, with the page in front of it under the
headers the host's nginx sends (`demo-front.py`). The run prints the name of a file: a whole
number written into it moves the maker's price and the mark by that many points, so the
service's keeper can be watched liquidating a position the screen holds.

## The venue

A member holds a seed and nothing else. Their wallet builds each request as a ring transaction
and signs it. The ring service is sent the signed request, makes the pool's proof and the ring's
proof, and sends the transaction as the relayer. It sees every note the request opens and the
member's nullifier secret, so it can tell which requests are one wallet's. It is not sent the
seed or the signing key, and the pool's circuit checks the member's signature. Every request
carries that signature, a close and a claim too, so the service cannot trade or close for a
member. No amount is sent: the wallet and the service each work the amounts out from the quote's
terms with the rules' own functions.

The service runs against the perps program with collateral, which `program/services` sets up and
publishes prices to, so it has no link to the chain of its own for prices. It writes every
request down before it sends it, and from those records keeps a book of the ring's open
positions. Its keeper goes over the book, liquidates a position that is below its maintenance
margin and closes a winner against a maker whose pool is short, and a wallet asks the service
what became of its positions. Every instruction that writes a position's note or a settlement
note states that note in the clear, so a service that starts with no journal reads the book back
from the chain before it serves. It needs no key for that, and it finds a position it was never
told of like any other. While it runs, its keeper reads the chain the same way before each pass,
so the book follows what others do: a position opened past the service, one another keeper
liquidated, one its member closed elsewhere.

The set-up comes after `perps-setup initialize` and `perps-setup admit`, and does only what the
ring needs: the pool takes the mint, the ring is registered, its till is made, the platform lets
it trade for members, and the relayer gets a token account. It is run on a localnet like this,
and prints each step before it sends it:

```bash
WHETHER_RPC_URL=http://127.0.0.1:8899 cargo run --release -p whether-perps-ring-venue --bin whether-ring-setup -- \
  setup --listing LISTING --perps-program PROGRAM --maker MAKER --relayer RELAYER \
  --deployer DEPLOYER_KEYFILE --platform PLATFORM_KEYFILE --out instance.json
```

`whether-ring-setup status` reads what the chain holds for the instance. `whether-ring-venue`
serves the instance that file names. It runs the keeper only with `--keeper-seconds`, and says
at its start when none runs. On the host it runs with it: Ben decided on 23 November 2026 that
the relayer's key pays for the keeper's transactions. Both take `--registry`, the platform's list of market numbers, and
refuse a listing that disagrees with it: the chain does not hold a market's name, so a listing
with another market's number would quote that market under this one's name.

Every program that sends checks the cluster's genesis hash first: devnet or a localnet, and
never mainnet or testnet. Nothing here has been run on devnet.

## A devnet build

The ring program carries its own address and a value that follows from it, and verifies against
keys from a setup of its nine circuits. The tenth circuit, `audit`, is set up with them: an
auditor's program verifies against its key, and the program on chain does not. For devnet all come from Ben: the address is that of a
key he holds, and he runs the setup, because whoever holds a setup's randomness can forge that
circuit's proofs. Neither step reads a key or sends anything.

```bash
# the address file, from the public address of the key the program will be deployed at
cargo run --release -p whether-perps-ring-venue --bin whether-ring-setup -- \
  ids --ring RING_PROGRAM_ADDRESS --out deployments/devnet/deployment.rs

# the setup of the ten circuits: once. Running it again makes new keys, and a deployed program
# accepts only the keys it was built with.
for c in open fund withdraw open_position close_position margin liquidate end claim audit; do
  cargo run --release -p whether-perps-ring-prover --bin whether-perps-ring-prover-setup -- \
    $c deployments/devnet/keys/$c --rust-vk deployments/devnet/${c}_vk.rs
done

# the address and the value agree, and the devnet build takes them
cargo test -p whether-perps-ring-sdk --no-default-features --features devnet,client
./build-sbf.sh devnet          # target/deploy-devnet/whether_perps_ring.so
```

What these write under `deployments/devnet` is public and is committed: the address file, ten
verifying keys and about 12 MB of proving keys. The devnet build refuses the insecure test keys,
so the setup must be run without `--insecure-test-keys`. This path was tried once with a
made-up address and a throwaway setup, which were deleted. This is the build only.
The order of steps that puts an instance on devnet, with the keys, the perps program's own
set-up, the listing and the host's services, is `../docs/ring_devnet.md`.

## Before it could hold real money

- Helius must activate the ring on mainnet. On a localnet rings activate themselves, and since
  10 November 2026 on devnet too.
- A ceremony for the nine circuits. The keys here come from a fixed public seed.
- A prover server of our own for the member's pool proof on the anonymous rail, which cannot be
  made on the member's device today. Ben decided on 10 November 2026 not to rely on Helius's.
- The numbers of the specification's section 8, which Ben has not set, and the decisions its
  sections 9, 15.9 and 15.18 leave open, with the design of section 17 that would settle the
  last two.
- The program's own id. The one here is a localnet id no one holds a key for.
