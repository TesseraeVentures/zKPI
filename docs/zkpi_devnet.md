# zKPI on devnet: what Ben runs

Version 0.1, 28 November 2026. This is the order of steps that puts the zKPI test at
`zkpi.whether.market`: the three perps on a second instance of the perps program with
collateral, the index and the weekly binary on `program/kpi`, the reader of Solana mainnet,
the services and the site. Ben began it on 28 November 2026, and section 17 says how far it
has been run. It is live since 29 November 2026: the seven services run on the host and
the site answers. Each step that makes a key, signs or
deploys is Ben's. Devnet only, with test tokens that are worth nothing. No mainnet
transaction is sent anywhere here: mainnet is read by a program that holds no key.

What the services are is in `docs/zkpi_services.md`. The plan is `docs/zkpi_plan.md` and the
two programs are `docs/zkpi_program.md`.

Every command below is in a block of its own and begins with its `cd`. Run each from the
block as it stands. The checkout is this worktree: where a block says `cd` to the repository,
it names the worktree's folder, so the commands are never run from another branch's copy.

## 1. Decided, and what is left

Decided on 28 November 2026 ("Approve as proposed", "Approve both"):

- A second instance of the perps program at an address of its own, with its own platform,
  house, keeper and relayer keys, on the present test mint (question 6).
- One attestor key on the host, with the program built for two of three (question 12).
- A quoting key of the house on the host, which signs the binary's quotes (question 13).
- The same host, 37.27.223.56, unlisted, at `zkpi.whether.market` (question 14).
- Solana's public devnet RPC first, measured (question 15).
- Margins of 20 and 5 moves, a fee of 0.0008 of notional on the perps and of 15 hundredths
  of a percent of the payout on the binary (question 10).
- A challenge window of two hours, in the cluster's own slots.
- The three collars on the cards: 0 to 2,400 SOL an epoch for the burn, 0 to 11,000 for the
  tips and 4.1 to 7.2 percent a year for the staking return ("Approve collars", the same day).
  A market's cap is set when it is listed and never changed.
- The quote service's own key on the host, `rfq`, which pays the fee and rent of each entry
  ("Yes, add it", the same day). It is the seventh key the host holds for this instance and
  holds devnet SOL only.
- A timer on the host lists each week's contract with the platform's key, which is there for
  the publisher already ("Keep the timer", the same day). Section 12 says how to turn it off
  and list by hand.
- Limits for paper trading ("give enough limits for users to be able to properly papertrade
  the markets", the same day). The faucet gives 5,000 test USDC at a time, which is the
  margin of 25 lots, to one address every ten minutes and 120 times an hour in all. The
  relayer relays 120 transactions a minute and the quote service gives 120 quotes a minute.
  The house is given 700,000 test USDC, of which 500,000 backs the perps and 100,000 the
  binary, and the relayer's stock is 5,000,000. They are in the two units and in the lines
  of sections 6, 8 and 9.
- The insurance fund waits ("we will look at the insurance fund once we are running a
  working market", the same day). Its target is nothing, so it takes nothing, and its share
  of the fee stays the 10% the plan names.
- The house takes 20 lots net in a market and 8 lots a slot, as its quoting settings on the
  cards say ("Leave it at 20", the same day). That is the most one side can open against it,
  whatever a visitor holds.

Left to you, each named where it is used:

1. **The numbers that no decision covers**, which `deploy/zkpi/numbers.example.json` takes
   from the weather instance or from the tests: 10.00 test USDC for one margin move of a lot,
   the mark's limit of 20 moves, the liquidation penalty and its two limits, no charge on the
   side most positions are on, and the bounds on a maker's settings.

## 2. What you need on the Mac

- `solana`, `solana-keygen` and `spl-token`, as for `docs/perps_devnet.md`.
- This worktree, clean and pushed, with the programs built (section 7).
- Rust as the repository pins it, the Linux target for the maker's toolchain, and clang, as
  the perps deploy already needs.
- The repository's own Python, which has pytest and PyYAML.

Every `solana` and `spl-token` line below names `--url devnet` and its keys itself.

## 3. The name

In Cloudflare's dashboard, for `whether.market`: an A record `zkpi` to `37.27.223.56`,
proxied, with the zone's TLS mode at "Full (strict)" as it is for the weather site. The
certificate is section 10.5, once the host has the port 80 site.

Ben added the record on 28 November 2026. The name answers with Cloudflare's address, the
same one `weather.whether.market` answers with, so it is proxied.

## 4. Keys

Twelve keys, in a folder of their own outside the repository. `--silent` keeps the seed
phrase off the screen. No session makes or reads any of them.

```
cd ~ && mkdir -m 700 whether-zkpi-devnet
```

```
cd ~/whether-zkpi-devnet && for name in deployer perps-program kpi-program perps-buffer kpi-buffer platform house keeper relayer attestor quoter rfq; do solana-keygen new --no-bip39-passphrase --silent --outfile $name.json; done
```

Their addresses, which are public, go in one file that the later lines read:

```
cd ~/whether-zkpi-devnet && for name in deployer perps-program kpi-program platform house keeper relayer attestor quoter rfq; do echo "$(echo $name | tr 'a-z-' 'A-Z_')=$(solana-keygen pubkey $name.json)"; done > addresses.env && echo "MINT=91Y9o1kV5oG8mFLCxKG1XHrJ95NDv5KdXWjp1cP6MdAH" >> addresses.env && cat addresses.env
```

`MINT` is the present test mint, the weather instance's (`docs/perps_devnet.md`, section 12).

| Key | What it is |
| --- | --- |
| `deployer` | Pays for both deploys and is both programs' upgrade authority. Stays on the Mac. |
| `perps-program`, `kpi-program` | Their addresses are the two programs' addresses. Stay on the Mac. |
| `perps-buffer`, `kpi-buffer` | The deploys' working accounts. Stay on the Mac. |
| `platform` | Lists the perps, publishes their terms, lists the indices and the contracts. On the host. |
| `house` | The house maker's key for the perps, and the maker whose pool backs the binary's quotes. On the host for the link. |
| `keeper` | The perps' keeper. On the host. |
| `relayer` | Pays the fee of each visitor's perp transaction and holds the faucet's test tokens. On the host. |
| `attestor` | Posts each epoch's observations. On the host. Devnet SOL only. |
| `quoter` | Signs the binary's quotes. It moves no money by itself. On the host. |
| `rfq` | The quote service's own: pays the fee and rent of each entry. On the host. Devnet SOL only. |

## 5. Devnet SOL

From Solana's faucet in a browser, https://faucet.solana.com, for the deployer's address,
and transfers from it to the others. What a program's account costs is the cluster's to say
on the day:

```
cd ~/whether-zkpi-devnet && solana rent 364480 --url devnet && solana rent 105968 --url devnet
```

Those are the sizes of the two builds of 28 November 2026. A deploy holds a program's rent
twice until it ends. The other keys pay fees and small accounts: the weather instance's
amounts were 2 for the relayer and 0.2 for the keeper, and the platform and the house have
three markets here where they had 840 there. The attestor posts three observations an epoch
and does the keeping. The quote service pays an entry's fee and the rent of its two accounts,
which comes back when they are closed.

```
cd ~/whether-zkpi-devnet && source ./addresses.env && solana balance $DEPLOYER --url devnet
```

One transfer for each key on the host that pays: the platform, the house, the keeper, the
relayer, the attestor and the quote service's. The quoting key pays nothing and needs none.
Each with its name and its amount in place of `PLATFORM` and `0.3`:

```
cd ~/whether-zkpi-devnet && source ./addresses.env && solana transfer $PLATFORM 0.3 --from deployer.json --fee-payer deployer.json --allow-unfunded-recipient --url devnet
```

## 6. Test tokens

The mint is the weather instance's, so its mint authority is that instance's deployer key,
in `~/whether-perps-devnet`. A token account for the house, the platform, the keeper and the
relayer of this instance, each at the address `spl-token` makes by default:

```
cd ~/whether-zkpi-devnet && source ./addresses.env && for owner in $HOUSE $PLATFORM $KEEPER $RELAYER; do spl-token create-account $MINT --owner $owner --fee-payer deployer.json --url devnet; done
```

It prints the four accounts' addresses, in that order. Keep the house's, the keeper's and
the relayer's in the file, each in place of `ADDRESS`:

```
cd ~/whether-zkpi-devnet && echo "HOUSE_TOKENS=ADDRESS" >> addresses.env
```

```
cd ~/whether-zkpi-devnet && echo "KEEPER_TOKENS=ADDRESS" >> addresses.env
```

```
cd ~/whether-zkpi-devnet && echo "RELAYER_TOKENS=ADDRESS" >> addresses.env
```

Test tokens for the house and for the relayer's faucet, in the amounts of section 1:

```
cd ~/whether-zkpi-devnet && source ./addresses.env && spl-token mint $MINT 700000 $HOUSE_TOKENS --mint-authority ~/whether-perps-devnet/deployer.json --fee-payer deployer.json --url devnet
```

```
cd ~/whether-zkpi-devnet && source ./addresses.env && spl-token mint $MINT 5000000 $RELAYER_TOKENS --mint-authority ~/whether-perps-devnet/deployer.json --fee-payer deployer.json --url devnet
```

The relayer's faucet gives a visitor 5,000 of these at a time, and the weekly binary takes
the same tokens: both programs are set up on this one mint.

## 7. The two programs

Build them, and remove the key files the build tool writes beside them, which nothing here
uses:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && CARGO_BUILD_SBF=$HOME/.local/share/whether-solana/bin/cargo-build-sbf ./build-sbf.sh && rm -f target/deploy/*-keypair.json
```

Deploy the perps program with collateral at this instance's own address. It is the same
build as the weather instance's at another address:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && solana program deploy target/deploy/whether_perps_collateral.so --program-id ~/whether-zkpi-devnet/perps-program.json --buffer ~/whether-zkpi-devnet/perps-buffer.json --keypair ~/whether-zkpi-devnet/deployer.json --url devnet
```

And the index and contract program:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && solana program deploy target/deploy/whether_kpi.so --program-id ~/whether-zkpi-devnet/kpi-program.json --buffer ~/whether-zkpi-devnet/kpi-buffer.json --keypair ~/whether-zkpi-devnet/deployer.json --url devnet
```

With `--buffer` nothing secret is printed if a deploy stops part way, and the same line run
again picks it up.

## 8. Set the perps program up, once

The two set-up programs, built for the Mac:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && cargo build --release -p whether-perps-services --bin perps-setup --bin kpi-setup
```

Each step checks the cluster's genesis hash before it sends and stops on anything but
devnet. The upgrade authority names the platform and the mint. The fund's share of the fee
is the plan's 10% and its target is nothing:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/perps-setup initialize --network devnet --program $PERPS_PROGRAM --keypair ~/whether-zkpi-devnet/deployer.json --platform $PLATFORM --mint $MINT --fund-target 0 --fund-share 0.1
```

The platform admits the house:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/perps-setup admit --network devnet --program $PERPS_PROGRAM --keypair ~/whether-zkpi-devnet/platform.json --maker $HOUSE
```

The house pays into its pool:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/perps-setup fund-pool --network devnet --program $PERPS_PROGRAM --keypair ~/whether-zkpi-devnet/house.json --maker $HOUSE --from $HOUSE_TOKENS --amount 500000
```

What it holds now, which signs nothing:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/perps-setup show --network devnet --program $PERPS_PROGRAM
```

A fund with a target is set later by hand with `perps-setup set-fund`, signed by the
platform, or by the publisher from a `fund` group in the numbers file, as on the weather
instance (`docs/perps_services.md`).

## 9. Set the index and contract program up, once

The challenge window is two hours in devnet's own slots. Measure the slot on the day:

```
cd ~ && curl -s https://api.devnet.solana.com -X POST -H 'Content-Type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"getRecentPerformanceSamples","params":[60]}' | python3 -c 'import json,sys; s=json.load(sys.stdin)["result"]; ms=1000*sum(x["samplePeriodSecs"] for x in s)/sum(x["numSlots"] for x in s); print(f"{ms:.0f} milliseconds a slot, {round(7200000/ms)} slots in two hours")'
```

At 400 milliseconds a slot, two hours is 18,000 slots. Put the two figures it prints in
place of `18000` here and of `400` in section 10.4. The upgrade authority names the
platform, the one attestor, the window, the fee and the mint:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/kpi-setup initialize --network devnet --program $KPI_PROGRAM --keypair ~/whether-zkpi-devnet/deployer.json --platform $PLATFORM --attestors $ATTESTOR --needed 1 --window 18000 --fee-bps 15 --mint $MINT
```

The platform admits the house as a maker of the binary:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/kpi-setup admit --network devnet --program $KPI_PROGRAM --keypair ~/whether-zkpi-devnet/platform.json --maker $HOUSE
```

The house pays into its pool there, which backs its side of every unit:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/kpi-setup fund-pool --network devnet --program $KPI_PROGRAM --keypair ~/whether-zkpi-devnet/house.json --maker $HOUSE --from $HOUSE_TOKENS --amount 100000
```

And names the key its quotes are signed with:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/kpi-setup set-quoter --network devnet --program $KPI_PROGRAM --keypair ~/whether-zkpi-devnet/house.json --quoter $QUOTER
```

The indices and the contracts are listed from the host, in section 11, because the file
they are listed from is made there.

## 10. The host

### 10.1 The deploy

From this worktree, clean and pushed:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7 && PYTHON=/Volumes/BHOBAN256/WhetherAlphaPerps/.venv/bin/python HOST=37.27.223.56 deploy/zkpi/deploy-zkpi.sh
```

It first asks the host which release of this instance it runs, and stops unless this commit
is that one or comes after it (`deploy/release-guard.sh`). It runs the reader's, the
maker's, the services' and the pages' tests, builds nine static Linux binaries, puts the
site together, copies the pack and installs it. It copies no key and sends nothing to any
chain. To go back to an earlier commit on purpose, name the release it replaces, which the
refusal prints, in place of `RELEASE`:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7 && REPLACES=RELEASE PYTHON=/Volumes/BHOBAN256/WhetherAlphaPerps/.venv/bin/python HOST=37.27.223.56 deploy/zkpi/deploy-zkpi.sh
```

It is a product of its own on the host and changes nothing of the weather site or of its
perps services:

| On the host | What |
| --- | --- |
| `/opt/whether-zkpi/releases/<commit>` | The binaries, the site, the reader's code, the units and this document. `current` points at the one in use. |
| `/opt/whether-zkpi/venv` | The reader's Python, with PyYAML and nothing else. |
| `/var/lib/whether-zkpi` | The readings and the history, the indices and the price file, the page's copy, the maker's log and outbox, the link's log and journal, the platform's registry. |
| `/etc/whether-zkpi` | Your files, root's alone. |
| `whether-zkpi`, `whether-zkpi-chain` | The user of the reader's job and the maker, and the user of the services that sign. |
| `whether-zkpi-read`, `-list` | The reader's job and the week's listing, each on a timer of three hours. |
| `whether-zkpi-maker`, `-publisher`, `-link`, `-keeper`, `-relayer`, `-attest`, `-rfq` | The seven services. |
| `zkpi.whether.market` in nginx | The site, `/data/`, `/api/` to the quote service on 127.0.0.1:3197 and `/perps/api/` to the relayer on 127.0.0.1:3196. |

The first run starts the maker and the reader's timer and says which of your files are
missing.

### 10.2 What the reader has kept on the Mac

The readings, the history and the calibration go to the host once. The reader's job there
does not read until the calibration has arrived:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7 && HOST=37.27.223.56 deploy/zkpi/push-data.sh
```

Then one run of the job now, without waiting for its timer:

```
cd ~ && ssh root@37.27.223.56 systemctl start whether-zkpi-read.service
```

### 10.3 The keys

The seven keys the host holds, each to the one name its unit is given:

```
cd ~/whether-zkpi-devnet && scp platform.json house.json keeper.json relayer.json attestor.json quoter.json rfq.json root@37.27.223.56:/etc/whether-zkpi/
```

A unit whose key is not there does not start, so leaving a key's file out is how to keep
that key off the host.

### 10.4 The numbers and the settings

The numbers file, as the release has it. Edit it on the host for anything of section 1,
point 1:

```
cd ~ && ssh root@37.27.223.56 cp /opt/whether-zkpi/current/deploy/zkpi/numbers.example.json /etc/whether-zkpi/numbers.json
```

The settings, which are all public here: Solana's public devnet RPC, the two programs, the
keeper's token account, the house, and the slot time of section 9 in place of `400`:

```
cd ~/whether-zkpi-devnet && source ./addresses.env && printf '%s\n' "WHETHER_RPC_URL=https://api.devnet.solana.com" "WHETHER_ZKPI_PERPS_PROGRAM=$PERPS_PROGRAM" "WHETHER_ZKPI_KPI_PROGRAM=$KPI_PROGRAM" "WHETHER_ZKPI_KEEPER_TOKENS=$KEEPER_TOKENS" "WHETHER_ZKPI_MAKER=$HOUSE" "WHETHER_ZKPI_SLOT_MS=400" | ssh root@37.27.223.56 'umask 077 && cat > /etc/whether-zkpi/zkpi.env'
```

If the public RPC proves too little, a hosted one's address goes in that file on the host
and nowhere else. Such an address carries its key: it is never put in the repository, in a
command here or in a chat.

Then the install again, which makes each file root's alone and starts the services:

```
cd ~ && ssh root@37.27.223.56 bash /opt/whether-zkpi/current/deploy/zkpi/host-install-zkpi.sh
```

### 10.5 The certificate

Once the name resolves, with your contact address in place of `EMAIL`:

```
cd ~ && ssh root@37.27.223.56 /opt/whether-zkpi/current/deploy/zkpi/host-tls-zkpi.sh EMAIL
```

## 11. List the indices, once

The chain's index begins where it is listed, and a contract whose window began before that
can never settle. So the indices are listed from the epoch before the first contract's
window. The host says which that is, from the reader's file:

```
cd ~ && ssh root@37.27.223.56 /opt/whether-zkpi/current/deploy/zkpi/host-setup-zkpi.sh from-epoch
```

Then the listing, signed by the platform, with that epoch in place of `EPOCH`:

```
cd ~ && ssh root@37.27.223.56 /opt/whether-zkpi/current/deploy/zkpi/host-setup-zkpi.sh list-indices EPOCH
```

It says "listed as index" three times. It can be sent once for each index.

## 12. What happens then

1. The publisher lists the three perps with their collars and publishes their terms. A
   market's cap is set here and never changed.
2. The maker reads the price file the reader's job logged, decides its update and leaves it
   in the outbox. The link opens the three markets for the house and sends it.
3. The attestor posts each index's observations after the epoch it was listed from, one an
   epoch, and makes each final once the window of section 9 has passed.
4. The listing's timer lists the week's contract once the indices hold the epochs before its
   window. To list by hand in its place:

```
cd ~ && ssh root@37.27.223.56 /opt/whether-zkpi/current/deploy/zkpi/host-setup-zkpi.sh list-contracts
```

   And to turn the timer off, so that only you list:

```
cd ~ && ssh root@37.27.223.56 systemctl disable --now whether-zkpi-list.timer
```

5. The quote service offers each side the reader's file prices, the relayer answers the perp
   terminal, and the keeper moves the marks.
6. Every three hours the reader's job reads mainnet, makes the files again and logs the
   price file for the maker. If it cannot read for 18 hours, the maker pauses every perp. The
   quote service stops quoting on a file older than two epochs.

## 13. Check it

On the host, as root. It reads only:

```
cd ~ && ssh root@37.27.223.56 /opt/whether-zkpi/current/deploy/zkpi/host-check-zkpi.sh
```

It shows the release, the seven services and the two timers, that each of your files is
root's alone, what the reader's job wrote, what the two programs hold on devnet, whether the
two services and the site answer, how much waits in the outbox, and the last lines of each
journal. Each service says in its journal once an hour what it asked of the RPC, which is
the measure question 15 asks for.

In a browser, `https://zkpi.whether.market/` is the board and `/perps/` the terminal. A
visitor's key is made by their browser. The terminal's faucet gives test tokens, and the
board's weekly binary takes them.

## 14. Stop it, and go back

To stop the instance, which leaves the weather site and its services as they are:

```
cd ~ && ssh root@37.27.223.56 systemctl disable --now whether-zkpi-read.timer whether-zkpi-collect.timer whether-zkpi-list.timer whether-zkpi-maker whether-zkpi-publisher whether-zkpi-link whether-zkpi-keeper whether-zkpi-relayer whether-zkpi-attest whether-zkpi-rfq whether-zkpi-vaults-keeper whether-zkpi-vaults-api whether-zkpi-ring-prover whether-zkpi-ring-venue
```

To stop new entries into the binary alone, the platform pauses the program. An observation,
a settlement, a claim and a refund go on:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/kpi-setup pause --network devnet --program $KPI_PROGRAM --keypair ~/whether-zkpi-devnet/platform.json
```

To go back to an earlier release, deploy that commit with `REPLACES`, as in section 10.1.
The host keeps the last five releases.

To take the site down and leave the services running, remove its two links and reload:

```
cd ~ && ssh root@37.27.223.56 'rm -f /etc/nginx/sites-enabled/zkpi.whether.market.conf /etc/nginx/sites-enabled/zkpi.whether.market-http.conf && nginx -t && systemctl reload nginx'
```

## 15. One risk, and one thing that cannot be changed later

- **The binary's price can be picked off.** The house prices it from whole epochs. A taker
  who works out the next epoch's observation before it is posted takes about a fifth of the
  payout on each unit they choose, at every half spread tried (`docs/zkpi_binary.md`).
- **A perp keeps the cap it was listed with.** The collars are approved. To change one after
  the perps are listed, the instance is made again.

## 16. What was checked, and what was not

Checked on this machine: the whole instance on a local validator, both programs on one mint,
from the perps' listing to a visitor who is given test tokens by the relayer and enters the
binary through the quote service (`program/run-localnet.sh`); the pages in a browser against
it (`program/run-zkpi-demo.sh`); the maker on the price file as the job logs it; the nine
binaries' build for Linux; and the units, the scripts, the nginx files and this document's
commands against the programs' own options (`tests/test_deploy_zkpi.py`).

On the host, on 29 November 2026: the deploy and the install ran to their end, nginx read these
files and passed its own test of them, the certificate's script ran, and the check of section
13 passed with all seven services running. Not checked: a trade on the live site, a week's
contract from its listing to its payment on devnet, and the public devnet RPC under these
services over a day.

## 17. What has been run

Ben ran these on 28 and 29 November 2026, each from the block as it stands. Every address
here is public.

| Step | What stands |
| --- | --- |
| Section 3, the name | `zkpi.whether.market` answers with Cloudflare's address |
| Section 4, the keys | Twelve keys in `~/whether-zkpi-devnet`, made by Ben |
| Section 5, devnet SOL | 10 to the deployer, and from it 0.3 to the platform, 0.3 to the house, 0.2 to the keeper, 2 to the relayer, 0.3 to the attestor and 1 to the quote service's key |
| Section 6, test tokens | The house holds 2,100,000 and the relayer 10,000,000: the two mints were run three times and twice. The extra is unused test tokens |
| Section 7, the programs | The perps program with collateral at `AjPKHJKkDdJhfePrrTQnJ2hGSntFAL3YfYGtdChbtKnw` and the index and contract program at `EbDR1mZtvp3j3JBgmsqZYzQ1SvkuMbjMdZVdnR9XftGv`, both the builds of commit `e722811` |
| Section 8, the perps program | Initialized with a fund target of nothing and a share of 10%, the house admitted, and 500,000 in its pool |
| Section 9, the index and contract program | Initialized with one attestor, a fee of 15 and a window of 29,988 slots: devnet's slot measured 240 milliseconds, so `WHETHER_ZKPI_SLOT_MS` is 240 in section 10.4. The house is admitted, 100,000 is in its pool there, and its quoting key is `3rPSCR6DWKRzhKu7Y3cGe1YNY8R8B5Q7fL4rwhKonYa8` |
| Section 10.1, the deploy | Release `391b30d38c43` is installed since 29 November 2026, 03:43 UTC. nginx passed its test with the site's files |
| Section 10.2, what the reader has kept | The Mac's readings, history and calibration are on the host, and the reader's job has run there since. Its list of readings is now the host's own |
| Section 10.3, the keys | The seven keys are in `/etc/whether-zkpi`, each root's alone |
| Section 10.4, the numbers and the settings | `numbers.json` is the release's example, unchanged. `zkpi.env` names Solana's public devnet RPC and a slot of 240 milliseconds. After the install all seven services run |
| Section 10.5, the certificate | https is on for `zkpi.whether.market` |
| Section 11, the indices | Listed from epoch 1096 as indices 1, 2 and 3 |
| Section 12, what happens then | The publisher listed the three perps and published their terms, the house quotes them, and the attestor posted epoch 1097 for each index |
| Section 13, the check | Every check passed on 29 November 2026, about 15:26 UTC |

The platform is `J3nzazCh8UQCZCELTA9L3XxTJ6tPfnVG4Qv2rsWUzL4s`, the house
`Eu1U5iJQv3ew4ieUS9h6Yb2fvekjWFWa6CFyUypC37gr` and the attestor
`7xPhM6EcyrkmzWGH4V7diGAYanwJsQWrijqfaAG79jxQ`. Every step of this document has been run.
When this was written no contract was listed yet: the listing's timer lists the one over
epochs 1097 to 1103. Cloudflare adds its analytics script to the page and the site's content
policy blocks it, which shows as one line in a browser's console.

## 18. The second stage: upgrade the index and contract program

Sections 18 to 21 were added on 29 November 2026 for the second stage
(`docs/zkpi_stage2.md`). None of their steps has been run: section 17 speaks of sections 3
to 13. They are in the order to run them, and each is yours.

This section puts the build that knows a second kind of contract, a slope, at the address
the first stage's program is at (`docs/zkpi_program.md`, part C). An option is a slope. The
program's accounts keep their layout, and a contract listed before keeps its address and
its rule. No card of options is approved, so nothing lists a slope once this is done:
section 21 is how a card is approved.

Build the programs, as in section 7:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && CARGO_BUILD_SBF=$HOME/.local/share/whether-solana/bin/cargo-build-sbf ./build-sbf.sh && rm -f target/deploy/*-keypair.json
```

The program's account on devnet holds 105,968 bytes, the size of the first build. The build
with the slope was 111,264 bytes on 29 November 2026, which is 5,296 more, so the account is
made that much longer first. The line takes the number from the build it has just made, so
it is right for the build that is deployed:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && solana program extend $KPI_PROGRAM $(( $(wc -c < target/deploy/whether_kpi.so) - 105968 )) --keypair ~/whether-zkpi-devnet/deployer.json --url devnet
```

It is signed by the program's upgrade authority, which pays the rent of the added bytes.
What that is, is the cluster's to say:

```
cd ~ && solana rent 5296 --url devnet
```

Then the upgrade, at the program's own address, signed by its upgrade authority:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && solana program deploy target/deploy/whether_kpi.so --program-id ~/whether-zkpi-devnet/kpi-program.json --buffer ~/whether-zkpi-devnet/kpi-buffer.json --upgrade-authority ~/whether-zkpi-devnet/deployer.json --keypair ~/whether-zkpi-devnet/deployer.json --url devnet
```

A deploy holds the build's rent a second time in its buffer until it ends, as in section 5.
To check it:

```
cd ~/whether-zkpi-devnet && source ./addresses.env && solana program show $KPI_PROGRAM --url devnet
```

It says the deployer's address as the authority, a data length of 111,264 bytes, and the
slot it was last deployed in. What the program holds is as it was, the three indices, the
week's contract and the house's pool:

```
cd ~ && ssh root@37.27.223.56 /opt/whether-zkpi/current/deploy/zkpi/host-setup-zkpi.sh show
```

The services on the host go on as they are: the release that is there reads the upgraded
program's accounts as it read the first build's.

## 19. The vault program

`program/vaults` is a third program (`docs/zkpi_vaults.md`). It trades on the perps program
of section 7 through an address of its own and changes nothing of that program.

### 19.1 Its key and its address

Two keys more, made by you as the twelve were. `vaults-program` is the program's address
and `vaults-buffer` the deploy's working account. Both stay on the Mac:

```
cd ~/whether-zkpi-devnet && for name in vaults-program vaults-buffer; do solana-keygen new --no-bip39-passphrase --silent --outfile $name.json; done
```

```
cd ~/whether-zkpi-devnet && echo "VAULTS_PROGRAM=$(solana-keygen pubkey vaults-program.json)" >> addresses.env && cat addresses.env
```

### 19.2 Devnet SOL

The build is 116,744 bytes, and a deploy holds its rent twice until it ends:

```
cd ~ && solana rent 116744 --url devnet
```

```
cd ~/whether-zkpi-devnet && source ./addresses.env && solana balance $DEPLOYER --url devnet
```

If the deployer holds less than twice that, Solana's faucet gives more, as in section 5.
Making a vault costs the platform the rent of the vault's account, its two token accounts
and one position for each market it trades. By the accounts' sizes that is about 0.03 SOL
for the two vaults, which is not measured on devnet.

### 19.3 Deploy it

The build of section 18 made it. Deploy it at its own address, with the deployer as its
upgrade authority:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && solana program deploy target/deploy/whether_vaults.so --program-id ~/whether-zkpi-devnet/vaults-program.json --buffer ~/whether-zkpi-devnet/vaults-buffer.json --keypair ~/whether-zkpi-devnet/deployer.json --url devnet
```

### 19.4 Initialize it, once

The set-up program, built for the Mac:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && cargo build --release -p whether-perps-services --bin vaults-setup
```

The upgrade authority names the platform, which makes vaults, and the one perps program
every vault trades on. Only the upgrade authority can, and only once:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/vaults-setup initialize --network devnet --program $VAULTS_PROGRAM --keypair ~/whether-zkpi-devnet/deployer.json --platform $PLATFORM --perps $PERPS_PROGRAM
```

### 19.5 The two vaults

A vault names its markets by their numbers in the perps program. The platform's registry on
the host says which number each has, and the relayer serves it:

```
cd ~/whether-zkpi-devnet && curl -s https://zkpi.whether.market/perps/api/registry -o registry.json && cat registry.json
```

Each vault is made by the platform with its rule, its markets, its cap, the least deposit it
takes, and the house as the maker whose curve it trades. A settlement epoch is a week, from
Thursday 00:00 UTC. A vault is valued only from terms published no more than 1,500,000 slots
ago, which is a little over four days at the 240 milliseconds measured in section 9. The
terms are published again once an epoch, so that is about two epochs: if the reader stops
for longer, a vault's settlement waits until it reads again.

The caps are set so that each vault's position is inside the 20 lots the house takes net in
a market (section 1). On the price file of epoch 1098, where 10.00 test USDC is one margin
move of a lot, with each figure rounded down:

| Vault | Cap | For each market | A lot at the index | The cap buys at 1x |
| --- | --- | --- | --- | --- |
| 1, the Validator Yield Lock: short SOL-APY-PERP | 10,000 | 10,000 | 5.044975 at 198.22 a point is 1,000.01 | 9.999 lots |
| 2, the basket: long SOL-REV-PERP | 3,000 | 1,000 | 427.336257 at 0.907235 is 387.69 | 2.579 lots |
| 2, the basket: long JITO-MEV-PERP | | 1,000 | 1,478.442565 at 0.175738 is 259.81 | 3.848 lots |
| 2, the basket: long SOL-APY-PERP | | 1,000 | 1,000.01 | 0.999 lots |

- The yield lock at its cap is short half of what the house takes. Its short grows as the
  index falls. At the floor of the collar, 4.1, it would have made 18.7% and a lot would be
  worth 812.70, so a vault that was at its cap would be short 14.609 lots, still inside 20.
- A market's point value is set when it is listed and is on the chain. `vaults-setup create`
  reads the index and the point value from the chain, says this arithmetic for the day
  before it sends, and refuses a cap whose position would be past what the maker takes.
- The second vault stands in for the Solana Fundamentals Index. FUND-IDX-PERP does not
  exist, so it is an equal-weight basket of the three perps that do.
- The house's curve does not fill all of the basket within a hundredth of the index, which
  is the most a vault's trade may be from it. With the house's quoting settings and nothing
  else on its book, it fills the whole of the staking return's part, 1.564 of the burn's
  2.579 lots and 0.128 of the tips' 3.848: about 1,638 of the 3,000. The rest stays in the
  vault's cash, and the crank looks again each hour. `docs/zkpi_services.md`, section 10,
  says why.

The yield lock:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/vaults-setup create --network devnet --program $VAULTS_PROGRAM --keypair ~/whether-zkpi-devnet/platform.json --number 1 --rule yield-lock --markets SOL-APY-PERP:7E --registry ~/whether-zkpi-devnet/registry.json --cap 10000 --min-deposit 10 --maker $HOUSE --period-secs 604800 --max-age-slots 1500000
```

The basket:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/vaults-setup create --network devnet --program $VAULTS_PROGRAM --keypair ~/whether-zkpi-devnet/platform.json --number 2 --rule basket --markets SOL-REV-PERP:7E,JITO-MEV-PERP:7E,SOL-APY-PERP:7E --registry ~/whether-zkpi-devnet/registry.json --cap 3000 --min-deposit 10 --maker $HOUSE --period-secs 604800 --max-age-slots 1500000
```

A vault's rule, its markets, its cap and its period cannot be changed once it is made. What
the program holds now, which signs nothing:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7/program && source ~/whether-zkpi-devnet/addresses.env && WHETHER_RPC_URL=https://api.devnet.solana.com target/release/vaults-setup show --network devnet --program $VAULTS_PROGRAM
```

Nothing acts on a vault until section 20: no service on the host knows the program yet.

## 20. The release with the vaults, and its two services

From this worktree, clean and pushed, as in section 10.1:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7 && PYTHON=/Volumes/BHOBAN256/WhetherAlphaPerps/.venv/bin/python HOST=37.27.223.56 deploy/zkpi/deploy-zkpi.sh
```

It builds twelve binaries where it built nine, serves two pages more, `/strategies/` and
`/portfolio/`, and installs two units more:

| Unit | What | Its key |
| --- | --- | --- |
| `whether-zkpi-vaults-keeper` | The crank: it settles a vault whose settlement epoch has come, pays each holding, and trades each vault toward its rule, at a moment chosen at random within two hours of a settlement | `keeper.json`, the perps keeper's, which is on the host. It pays fees and signs for nothing else |
| `whether-zkpi-vaults-api` | What a visitor's browser talks to at `/vaults/api/`, on 127.0.0.1:3199: it reads the vaults for the two pages and prepares a deposit, a cancel or a withdrawal for the visitor's own key to sign | `rfq.json`, the quote service's own, which is on the host. It pays each request's fee and the rent of a visitor's first holding |

No new key goes on the host. The second line is a new use of the quote service's key, and
yours to accept or not: that key holds devnet SOL only, and a first holding's rent does not
come back, since a holding's account is never closed. What one costs:

```
cd ~ && solana rent 128 --url devnet
```

The service opens 60 first holdings an hour at the most. To keep that key out of it, leave
the unit stopped: the pages then say the vaults' service is not running.

Until the settings name the vault program, both units are passed over when they are
started: `systemctl status` shows each as inactive, skipped by its own condition, nothing of
them runs, and the check of section 13 says the vaults are not set up and does not fail for
it. So this release may be deployed before section 19 is done. It then changes nothing on
the host but the pages, where the two new ones say the vaults' service is not running.

Once section 19 is done, write the address beside the other settings:

```
cd ~/whether-zkpi-devnet && source ./addresses.env && echo "WHETHER_ZKPI_VAULTS_PROGRAM=$VAULTS_PROGRAM" | ssh root@37.27.223.56 'cat >> /etc/whether-zkpi/zkpi.env'
```

And start the two:

```
cd ~ && ssh root@37.27.223.56 systemctl restart whether-zkpi-vaults-keeper whether-zkpi-vaults-api
```

Then the check of section 13, which now asks that both run, shows what the vault program
holds, and asks the vaults' service for the vaults on the host and through the site:

```
cd ~ && ssh root@37.27.223.56 /opt/whether-zkpi/current/deploy/zkpi/host-check-zkpi.sh
```

In a browser, `https://zkpi.whether.market/strategies/` shows the two vaults and takes a
deposit of test USDC, and `/portfolio/` shows what the browser's address holds. A deposit
waits for the vault's next settlement. A vault may settle once in the settlement epoch it
was made in, so the first deposit into each is taken in at the crank's next pass, and the
vault trades within two hours after.

To stop the vaults' two services alone:

```
cd ~ && ssh root@37.27.223.56 systemctl disable --now whether-zkpi-vaults-keeper whether-zkpi-vaults-api
```

A vault that nobody cranks settles nothing and trades nothing. Its holders' requests wait,
and anyone may still send each step.

## 21. Approve a proposed card

A contract card or a card of options is approved by its id in `binary.listed` of
`configs/zkpi/cards.yaml`, and by nothing else. It is a commit and a deploy. Until then the
card is shown as proposed, nothing lists it and the house quotes no price for it
(`docs/zkpi_services.md`, sections 8.2 and 9.5). A card of options needs the program of
section 18 first.

The edit, with the card's id in place of `CARD`, such as `SOL-BURN-RANGE-7E`:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7 && perl -0pi -e 's/(\nbinary:\n(?:[^\n]*\n)*?  listed:\n(?:  - \S+\n)+)/$1  - CARD\n/' configs/zkpi/cards.yaml
```

The cards' document says which cards are approved, and is made again from the file:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7 && /Volumes/BHOBAN256/WhetherAlphaPerps/.venv/bin/python -m zkpi cards
```

The tests hold the list as it was: they state which cards are approved, and so do the
fixtures the services are tested on. They say what still states the old list, and that is a
session's work to bring to the new one before the commit:

```
cd /Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7 && /Volumes/BHOBAN256/WhetherAlphaPerps/.venv/bin/python -m pytest -q tests/test_zkpi_cards.py tests/test_zkpi_chain.py tests/test_zkpi_publish.py tests/test_zkpi_option.py < /dev/null
```

Then commit, push and deploy as in section 20. On the host the reader's job writes the
card's contracts as ones that may be listed, at its next run. The listing's timer lists
each with the platform's key when its time comes, and the quote service offers its sides
(section 12). To take an approval back, remove the id and deploy again: a contract that is
listed stays on the chain and settles, and the house stops quoting it.

## 22. The Privacy Ring on devnet

Nothing in this section has been run yet. Ben creates the ring program's key, runs the Groth16
key setup for all twelve circuits (never with `--insecure-test-keys`), deploys `whether_perps_ring`,
and links it to both `program/collateral` (for private perps) and `program/kpi` (for private
binary, range, protocol revenue, and option contracts).

### 22.1 Generate the devnet ring program key and address file

```
cd ~ && solana-keygen new --no-bip39-passphrase -o ~/zkpi-ring-program.json
```

```
cd /Volumes/BHOBAN256/zKPI/rings && cargo run --release -p whether-perps-ring-venue --bin whether-ring-setup -- ids --ring "$(solana-keygen pubkey ~/zkpi-ring-program.json)" --out deployments/devnet/deployment.rs
```

### 22.2 Run the Groth16 setup for all twelve circuits

Run once on Ben's machine. Each circuit writes its verifying key into `rings/deployments/devnet/`
and its proving key into `rings/deployments/devnet/keys/`:

```
cd /Volumes/BHOBAN256/zKPI/rings && for c in open fund withdraw open_position close_position margin liquidate end claim audit enter_contract claim_contract; do GOTOOLCHAIN=go1.27.3 cargo run --release -p whether-perps-ring-prover --bin whether-perps-ring-prover-setup -- "$c" "deployments/devnet/keys/$c" --rust-vk "deployments/devnet/${c}_vk.rs" || exit 1; done
```

### 22.3 Build and deploy the devnet ring program

```
cd /Volumes/BHOBAN256/zKPI/rings && CARGO_BUILD_SBF=$HOME/.local/share/whether-solana/bin/cargo-build-sbf ./build-sbf.sh devnet
```

```
cd /Volumes/BHOBAN256/zKPI/rings && solana program deploy --url https://api.devnet.solana.com --program-id ~/zkpi-ring-program.json --upgrade-authority ~/deployer.json target/deploy-devnet/whether_perps_ring.so
```

### 22.4 Initialize the ring beside both zKPI programs

Register the ring with the shielded pool program (SPP) and link it to `program/collateral`
(`SetRing`) via `whether-ring-setup setup`, then register `program/kpi` on the ring (`SetKpi`,
tag 15) and register the ring authority on `program/kpi` (`SetRing`, tag 18) with the platform
key. Build the browser WASM wallet (`cd rings/wallet && ./build-browser.sh`) and run
`whether-ring-venue` bound to `127.0.0.1:3198` behind the `/ring/` proxy block in
`deploy/zkpi/nginx/zkpi.whether.market.conf`.

