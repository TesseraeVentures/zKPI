# zKPI markets on the weather perps stack: a plan

Version 0.2, 28 November 2026. Ben approved it the same day: asked "Approve the first stage as
proposed in the plan's section 9?", he answered "Approve as proposed". So each proposal in
brackets in section 9 is his decision. Section 11 says what is built since and what was found.
No key was made, nothing was sent to any chain and no deploy was run.

It follows the two documents Ben gave on 28 November 2026: "zKPI Markets VC & Market Maker
Positioning Deck (v1.1)" and "zKPI Markets Product & Technical Specification v1.1", called the
deck and the specification below. Where they ask for something the rules of `CLAUDE.md` forbid,
the rules win, and section 9 says where.

## 1. In short

- **Most of a KPI perp is already here.** In `program/core` a market is a number with terms.
  A perp on staking return, tips or fee burn lists on the perps program with collateral as it
  is: the fill rule, margin, partial liquidation, the insurance fund, the keeper, the relayer,
  the ledger, the partner API and the trading screen all carry over.
- **Three things on chain are new.** A cap on the curve (core has a floor and no cap), a
  contract that settles once at a date (nothing in the programs expires or settles), and a
  quote a maker signs for one taker (every trade today fills a maker's public curve).
- **The data can be read from Solana itself.** Each of the three flagship measures is worked
  out from accounts and sysvars on mainnet, with no price feed and no third party in the
  settlement path. Section 4 has the readings taken on 28 November 2026.
- **The specification's privacy model is not the ring's.** The ring that is built hides who
  trades and states each position in the clear. The specification hides size and terms and
  shows the address. Section 3.4 and question 11.
- **Two of the specification's three collars do not hold today's values.** Burn is near 200
  SOL per 216,000 slots against a floor of 1,000, and tips are near 1,300 SOL a day against a
  floor of 20,000. Section 4.5.
- **The first stage** is devnet, test tokens, the three flagship perps and one binary, settling
  end to end, at zkpi.whether.market with its own program addresses, services, release folder
  and nginx site. Section 6.

## 2. What the documents ask for

The deck: confidential derivatives on Solana's fundamentals inside a Helius Privacy Ring.
Binary and range contracts, scalar perps on a 7-day EMA inside a floor and a cap, later options
and strategy vaults. Three flagship markets: SOL-APY-PERP, JITO-MEV-PERP and SOL-REV-PERP.
Quotes by RFQ off chain, settlement in one transaction on chain, values read from Solana state
at a slot height or from an attested indexer with a challenge window.

The specification's Milestone 1 is devnet only: Groth16 verifier programs on devnet, indexers
for the first targets, binaries and scalar perps settling end to end, circuits 1 to 4 at
160,000 compute units or less, and one transaction within the CPI depth limit. Its section 10
holds nine design decisions dated 28 November 2026, which take precedence over its earlier
sections. Its section 11.3 says the collars are provisional and are reset from measured
history, and that margin is calibrated on at least 12 months of backfilled index history.

## 3. What exists, by file

### 3.1 The rules: `program/core`, `wat/impact.py`, `maker/whether-fill`

| The specification | What exists | Verdict |
| --- | --- | --- |
| A perp on a number with a floor and a cap | `program/core/src/lib.rs`: `Settings` has `floor`, and `Market::quote` and `trade` hold the curve at the floor (`mean_above`, `held_until`). There is no cap anywhere in core | The floor is done. The cap is new: section 5.3 |
| Prices to six decimals, rounded down | Prices are `i64` millionths, sizes thousandths of a lot, money raw USDC with six decimals, `i128` checked arithmetic | Done |
| Initial margin 20%, maintenance 5% of notional, at most 5x | `program/core/src/collateral.rs`: `Terms` holds margin for a lot as a multiple of the daily move times the point value (`per_lot`, `requirement`) | Another way. The same figures can be set through the price file, with no change to the program: section 5.2 |
| Liquidate in full at the index, bounty 0.5% of notional | `size_to_close` and `liquidate` close the least part that restores the position. The penalty is split half to the keeper and half to the fund | Another way: partial, as Ben approved on 11 November 2026 |
| Shortfall from an insurance fund fed by 10% of fees, then shared across the winning side | `revenue_share`, `SetFund`, and `reduce`, which pays winners against a short pool pro rata | Done. The fund's share starts at 10% already |
| Mark is the median of three makers' quotes, within 5% of the index. Margin and liquidation use the index only | `mark` is the median of the platform's reference and the fresh makers' fair values, held to `mark_max_move` | Another way. With one maker the two agree: section 5.2 |
| Hourly funding, mark less index, capped at 0.75% an hour, one cumulative index a market | `apply_funding` runs once when the issue moves on: the published roll plus a skew term. `TermsAccount` holds `funding_index` | Another way. With fewer than three makers the specification's own rule gives zero funding. Section 5.2 and question 9 |
| Open interest capped at a multiple of the insurance fund, an account at 10% of that | `program/collateral/src/limits.rs`: a cap for each trader and a daily loss limit for each maker and market, and the maker's `max_inventory` and `slot_cap` | Partly. A cap that follows the fund is not built |
| A toxic list | `SetTagged`: a tagged trader may only reduce | Done |
| Invariants stated in Lean 4, proofs left as placeholders | `program/core/src/proofs.rs`: 21 properties proved with Kani and ten lemmas with Z3 when this plan was written, and 33 and seventeen since packages 3 and 4 (`docs/formal_verification.md`). It is not finished | Another way. The new rules have Kani properties with the same statements: section 5.4 |

### 3.2 The programs: `program/collateral`, `program/tranches`

- `program/collateral` has 39 instructions. A KPI perp needs none added to list, quote, trade,
  mark, liquidate or pay a fee: `ListMarket`, `PublishTerms`, `OpenMarket`, `PublishUpdate`,
  `Trade`, `AddMargin`, `RemoveMargin`, `UpdateMark`, `Liquidate`, `ReduceMaker`, `SetFund`.
- A market is `market: u16` and `days: u16`. City names and tenor names exist only off chain,
  in the publisher's registry and the price file.
- The program takes its address as a parameter, so the same build can be deployed a second
  time at another address. That is how zKPI stays apart from the weather instance.
- **No instruction settles anything at a date.** `docs/dated_cover.md` designs a position that
  locks both sides' money and settles once on a posted value. It is a proposal and is not
  approved. A binary is the same shape with a step for a payout.
- **No instruction takes a quote signed for one trade.** `docs/zk_tee.md`, section 6, says the
  same, and that such an instruction comes to Ben when its design is written.
- The maker's vault (`OpenVault`, `Deposit`, `Withdraw`) and `program/tranches` are pools
  behind a maker. The specification's strategy vaults are takers that run a rule. They are a
  different thing and are not in the first stage.
- The zk-TEE (`program/collateral/src/attest.rs`) is a Groth16 proof checked on chain today:
  `RegisterAttestedQuoter` used 111,462 compute units on the local SVM.

### 3.3 The services: `program/services`

| Service | What it does today | For zKPI |
| --- | --- | --- |
| `perps-publisher` | Lists markets and publishes terms from a price file, a numbers file and a registry | Reused. It reads a KPI price file of the same shape |
| `maker run` with `perps-link` | The house quotes from the price file and its updates reach the chain | Reused, as a second instance with its own settings |
| `perps-keeper` | Moves marks, liquidates, closes winners against a short pool | Reused |
| `perps-relayer` | Serves the screen and its API, pays visitors' fees, gives test tokens, streams by WebSocket | Reused, on its own port, serving `site/zkpi` |
| `perps-ledger` | Fees, volume and open interest from the chain, with no key | Reused. It is the specification's public telemetry |
| Partner API | Keys, bulk orders, statements, a stream | Reused as it is |
| `perps-desk layoff` | The house asks desks we run for a price on a block. A desk's answer is its own on-chain curve | Not the specification's RFQ. A quote for one taker is new: section 5.5 |

Every service refuses any cluster but devnet or a local validator by checking the genesis
hash. A reader of mainnet is a new kind of program for this repository: section 5.1 says how
it is kept from ever sending.

### 3.4 The ring: `rings/`

The specification names five circuits. The ring has ten, in gnark on Helius's `gnarksdk`,
Groth16 on BN254, checked on chain with `groth16-solana`.

| The specification's circuit | The ring's | Verdict |
| --- | --- | --- |
| 1. BinaryMatchAndEscrowCircuit | none | New |
| 2. BinaryClaimCircuit | `claim` is close in shape: it takes a settlement note into the account note | New, built from `claim` |
| 3. ScalarPerpPositionCircuit | `open_position` (7,012 constraints), `close_position` (6,718), `margin` (6,166) | Done, in three circuits |
| 4. LiquidationProofCircuit | `liquidate` (4,104) and `end` (3,681) | Done |
| 5. KPIOptionSettlementCircuit | none | Not in the first stage |

Three differences from the specification, each stated once:

- **What is hidden.** The ring is a custom ring: the chain is never told who a member is, and
  since section 17 of the collateral specification every position's size, side, entry and
  margin are stated in the clear, so that anyone can liquidate it. The specification uses the
  Default Ring: the address shows, and size and terms are sealed, with keepers holding a key
  to each position. `docs/shielded_fills.md` on `claude/venue-shielding-a5dcf5` is a proposal
  for sealed sizes. It is not approved and not built.
- **The toolkit.** The specification names XARK, a Rust circuit toolkit that is public, MIT
  licensed and marked experimental and unaudited. The ring uses gnark, which Ben chose again
  on 26 November 2026 for the zk-TEE ("Yes, the rings' stack").
- **The size of a transaction.** On a localnet the ring's transactions use 283,000 to 358,000
  compute units and 1,590 to 1,899 bytes, because each carries the pool's proof and the ring's
  proof and calls the perps program. The specification's targets are 160,000 units and about
  1,279 bytes for a whole transaction. One proof's check fits in 160,000. A whole ring
  transaction does not. No CPI depth has been recorded: it is measured in package 8.

The ring on account notes has not been on devnet. Its instance waits for Ben's steps in
`docs/ring_devnet.md`, and a ring for zKPI waits behind it.

### 3.5 The screen and the deploy

- `site/perps` trades through the relayer with a key the browser makes and keeps. It checks
  each transaction before the key signs (`wallet.js`: `checkMessage`). It says "devnet test",
  "TEST TOKENS" and "worth nothing" where a visitor sees a figure. Its tests are in
  `site/test`, under Node with no packages.
- `deploy/perps` builds, installs and checks the perps services under
  `/opt/whether-weather/perps`. `deploy/release-guard.sh` stops a deploy whose commit does not
  come after the host's release. The host's nginx serves `weather.whether.market` to
  Cloudflare only, with a Let's Encrypt certificate (`deploy/host-tls.sh`).
- Ports in use on the host: 3190, 3192, 3193, 3194 and 3195.

## 4. Where each number comes from

Ben asked on 28 November: can the data be read directly from the L1. Yes. The readings below
were taken that day from Solana's public mainnet RPC, with no account and no key. Reading is
not sending: no transaction is made and the reader holds no key.

### 4.1 The slot and the epoch have changed

Slots now take about 0.2 seconds. The public RPC reported 280 to 285 slots a minute. So
216,000 slots, which the specification treats as a day, is about 12.7 hours, and an epoch of
432,000 slots is about 25 hours. Votes are no longer transactions since the consensus change
of October 2026, which cut the base-fee burn by more than half. Any 12-month history of these
measures has breaks at each of those changes.

### 4.2 SOL-APY-PERP: staking return

- **From the chain:** the sysvar `SysvarEpochRewards1111111111111111111111111` holds the
  epoch's inflation paid (`total_rewards`), and it can be read all epoch. The sysvar
  `SysvarStakeHistory1111111111111111111111111` holds the stake in effect for each of the last
  512 epochs.
- **Read on 28 November 2026, epoch 1099:** `total_rewards` 61,831.6 SOL for epoch 1098, and
  424,208,798 SOL in effect. That is 0.01458% an epoch. At a nominal 365 epochs a year it is
  about 5.3% a year before MEV, and at the slot rate measured that day nearer 5.0%. The card
  fixes which of the two the index is.
- **The MEV part:** tips divided by the same stake, from section 4.3. On epoch 1097 it adds
  about 0.1% a year.
- **A second reading to check against:** the JitoSOL pool account
  (`Jito4APyf642JPZPx3hGc6WWJ8zPKtRbRs4P815Awbb`) holds `total_lamports` and
  `pool_token_supply`. Their ratio was 1.313895. Its growth is one pool's return, not the
  network's, so it is a check and not the index.
- **On mainnet a program could read both sysvars itself**, with no reader at all. On devnet it
  would read devnet's own values, so the devnet test carries mainnet's value across.

### 4.3 JITO-MEV-PERP: tips

- **From the chain:** Jito's tip distribution program
  (`4R3gSG8BpU4t19KYj8CfnbtRpnT8gtk4dvTHxVRwc2r7`) holds one account for each validator and
  epoch. One request for the program's accounts of a finished epoch, summing each account's
  claim total, gives the epoch's tips. The public RPC allows it.
- **Read on 28 November 2026:** epoch 1097 gave 614 accounts and 1,340.134700784 SOL. An
  independent service, Trillium, reports 1,340.1347 for the same epoch.
- **Limits:** the total is on chain only once the epoch's root is posted, some hours after the
  epoch ends, and old accounts are closed, so the chain gives recent epochs only. History
  needs another source: section 4.6.

### 4.4 SOL-REV-PERP: burn

- **From the chain:** total supply (`getSupply`) falls with every burned fee. Two readings
  inside one epoch, both after the epoch's rewards are paid out, differ by exactly what was
  burned between them.
- **Read on 28 November 2026:** supply fell 85,010,000 lamports over 95 slots, which is 34,004
  signatures at 2,500 lamports each, and about 193 SOL per 216,000 slots. Trillium's count of
  signatures for epoch 1097 gives about 204 on the same measure.
- **Limits:** supply can be read only at the present slot, so a reading that is missed cannot
  be taken later. The reader takes several an epoch and keeps each raw answer with its hash.
  Anyone can check a published value another way, by counting signatures in the epoch's
  blocks. No sysvar holds supply, so a program cannot read this one itself, on any cluster.

### 4.5 The specification's collars against these readings

| Market | The specification's collar | Read on 28 November 2026 |
| --- | --- | --- |
| SOL-APY-PERP | 4.0% to 12.0% | about 5.0% to 5.3% before MEV |
| JITO-MEV-PERP | 20,000 to 150,000 SOL | about 1,300 SOL an epoch, which is about a day |
| SOL-REV-PERP | 1,000 to 25,000 SOL per 216,000 slots | about 200 |

Two of the three would sit pinned at the floor. The specification's section 11.3 already says
each collar is reset from history to hold at least twice the observed range. Package 2 does
that from measured data. No collar from the documents is shown to a visitor.

### 4.6 Sources, and what each asks of Ben

| Source | Used for | Account or key | Terms |
| --- | --- | --- | --- |
| Solana's public mainnet RPC | every reading in 4.2 to 4.4, about 30 requests a day | none | Solana's documentation says it is not intended for production applications and may block heavy use. 100 requests in ten seconds an address |
| Helius, mainnet, on the free plan Ben has | the same readings, steadier | the key Ben already holds | the same 1,000,000 credits a month the devnet services draw on. These readings cost about 100 credits a day |
| Trillium, `api.trillium.so` | history by epoch for all three measures, and a check on each new value. Epoch 600, of April 2024, was served. How far back it goes is not checked | none | its answers carry a CC BY 4.0 licence that asks for the credit "Fueled By Trillium \| Solana". Its rate limits are not published |
| Jito's API, `kobe.mainnet.jito.network` | tips by day since January 2023 and by epoch | none | its terms page could not be read by a program. Ben reads it before we rely on it |
| Solana Compass | a second check by epoch | not stated | asks for a credit with a link |
| validators.app | not needed | an account and a token | not proposed |
| Dune | not needed | its API needs a trial or a paid plan | not proposed |
| Pyth | a SOL price in dollars | a key, since August 2026 | not proposed. Every first-stage index stays in SOL or percent, as the specification's decision 5 prefers |

Nothing here is accepted for Ben. The first stage needs one RPC for the readings and one
source of history. Questions 1 and 2.

## 5. What is new, and how large

Sizes are rough. Small is about one working session of this kind, medium a few, large more.

### 5.1 The reader and the index (two packages, medium)

A Python package beside `wat`, called `zkpi`.

- **The reader** takes the readings of section 4 at set points in each epoch, by slot. It
  holds no key and has no code path that sends: its RPC client is a list of read methods, and
  a test fails if any other method is added. It keeps each raw answer, its slot and its hash.
- **A methodology card for each contract**, as the specification's decision 5 asks: accounts
  and program ids, the formula, units, rounding to six decimals rounded down, what happens
  when a reading is missing. The cards are files the reader, the page and the tests all read.
- **The index** is the 7-step EMA with `alpha = 2 / (7 + 1)`, held inside the collar, in whole
  numbers. I propose one step an epoch, since two of the three measures exist only by epoch
  and an epoch is now about a day (question 3).
- **Replay.** Each published value names its inputs and the hash of the code. A command
  recomputes every value from the kept answers and fails on any difference.
- **Calibration,** before any market is listed: the collar from twice the observed range, the
  daily move, the specification's test that maintenance margin covers the 99th percentile move
  over six hours, and how much of each step the published roll cancels. Its report holds only
  measured figures and names the breaks of section 4.1. The burn's present regime is about
  five weeks old, so its margins rest on a short history. The report says so.
- **The price file.** The same rows the perps services read today (`fair`, `daily_move`,
  `margin_move`, `roll_per_day`, `floor`), with `cap` added.

### 5.2 KPI perps on the existing program (small)

No instruction is added. What changes is what the price file says.

- **Fair value is the index.** The platform's reference and the house's fair value are the
  same number, so the mark is the index while the house is the only maker.
- **Funding goes with the roll, as built.** An EMA moves toward its newest input in a way
  everyone can see coming. The published roll is that expected step, and the program already
  charges it as funding when the issue moves on and carries the mark over by it. A holder is
  then paid only for news. This is the weather perps' own device, and it needs no mark from
  three makers. The specification's hourly funding comes back when there are three makers.
- **Margin of 20% and 5% of notional** is reached by setting `margin_move` to 1% of the index
  and the multiples to 20 and 5 in the numbers file, where the measured daily move is not
  larger. The calibration can only raise it.
- **A fee of 8 basis points of notional,** in test tokens, through the fee the program already
  charges (question 10).

### 5.3 A cap on the curve (medium, and a change to contract two)

Without a cap the house can be made to buy above it. When the index is at its cap and the
house is short, the curve's bid rises above the cap. A trader who sells there is short above a
price the index can never pass. That is the floor's fault of 27 November in a mirror. The fix
is the same: hold the curve at the cap in `wat/impact.py`, `maker/whether-fill` and
`program/core`, with the floor's proofs repeated for it and new fill cases. A weather market
has no cap, so its fills must not change by one millionth: a test holds
`aomi-app/tests/fill_cases.json` as it is. Where the cap is kept in the accounts, so that the
live weather instance's accounts still read, is part of the design that comes to Ben.

### 5.4 The index on chain and the binary (large, a new program)

A new program, `program/kpi`, beside the others. The perps program is not touched by it.

- **Index accounts.** One for each index: its card's hash, its collar, each epoch's
  observation as posted, and the EMA, which the program works out itself in whole numbers. So
  "the index stays inside its collar" is a property of the program and is proved, as the
  specification's Lean file states it.
- **Who posts.** Attestor keys the platform names, with a count that must agree. The
  specification asks for three independent attestors and two of three. On devnet every
  attestor would be ours (question 12).
- **A challenge window.** A posted value can be replaced by the attestors inside the window,
  and stands after it. The specification's bond is not in the first stage.
- **A binary or a range contract.** It names an index, a window of epochs, and one to three
  levels. Each pair is backed by exactly 1.00 test USDC, locked at entry by both sides. After
  the window and the challenge window anyone may settle it from the posted observations and
  anyone may claim. If no value is posted in time, each side takes back what it locked.
- **Entry by a signed quote.** The taker's transaction carries a quote the maker's quoting
  key signed: the contract, the side, the size, the price and a last slot. The program checks
  the signature and locks both sides in one transaction.
- **Proved with Kani:** the collar, the escrow kept whole through a fill, and a settlement that
  pays out exactly what was locked. These are the specification's first three theorems.

### 5.5 Quotes on request (medium)

A service, `kpi-rfq`, in `program/services`. A taker asks for a price on a binary. The request
goes to the makers registered for it, and never with the taker's address. A quote is firm
until its last slot, about 30 seconds, with no second look. The house's quote comes from a
pricing rule measured on the index's history and backtested before the contract is listed, as
`docs/dated_cover.md` did for covers. Quotes travel over TLS. The service can read them, which
the specification's decision 6 accepts for a first version. Perps keep trading against the
house's public curve in the first stage (question 13).

### 5.6 The screen (medium)

`site/zkpi`, plain files with no packages, tested under Node like `site/perps`.

- A board of the three perps: the index and its history from measured data, the collar, the
  mark, and the card.
- A terminal to trade a perp with test USDC, on the pattern of `site/perps`.
- A board for the binary: the level, the time left, a quote on request, the outcome, a claim.
- The cards, and for each value its inputs and how to replay it.
- On every page: this is a test on Solana devnet, the tokens are worth nothing, nothing here
  is an offer, and positions opened on this page are public.
- No figure from the deck or the specification appears. No fund, market maker, revenue figure,
  yield-bearing collateral or launch is named.

### 5.7 The deploy (small to medium)

`deploy/zkpi`, apart from the weather site and the perps services: its own nginx site for
`zkpi.whether.market`, its own release folder `/opt/whether-zkpi/releases`, its own state and
secrets folders, its own units named `whether-zkpi-*`, ports 3196 and 3197, and its own guard
against the release the host runs. A runbook, `docs/zkpi_devnet.md`, gives Ben each command
with its `cd`.

### 5.8 The ring for KPI perps (medium, mostly reuse)

The ring as built trades whatever markets its listing names, so a ring instance beside the
zKPI perps instance needs a listing and a run on a localnet, not new circuits. That run
records compute units, bytes and CPI depth against the specification's targets. The binary's
two circuits, and sealed sizes, are a second stage.

## 6. The first stage

It fits the specification's Milestone 1 and the project's rules.

- **Where:** Solana devnet only. Test tokens only. Ben makes every key and runs every deploy.
- **What trades:** SOL-APY-PERP, JITO-MEV-PERP and SOL-REV-PERP as perps, and one binary that
  settles weekly on a Friday at 16:00 UTC, at the first slot after it.
- **Which binary:** I propose a weekly over and under on the burn, on the same readings as
  SOL-REV-PERP, with its level at the trailing median as the specification's decision 8 says.
  The specification's SOL-FEES-7D needs the priority fees of every block, about 400,000 blocks
  a day, which no free source lets us replay (question 5).
- **End to end:** a reading on mainnet, an observation posted on devnet, the index stepped on
  chain, terms published, a perp opened, marked, liquidated and closed, a binary quoted,
  entered, settled and claimed, and one left unposted and refunded.
- **Against Milestone 1:**

| Its criterion | The first stage |
| --- | --- |
| Groth16 verifier programs on devnet | The ring program with its nine checked circuits, once Ben has run the ring's devnet steps. The perps program with collateral carries the zk-TEE's verifier, in a build that refuses every proof until Ben's set-up has made its key |
| Circuits 1 to 4 at 160,000 units or less | Circuits 3 and 4 exist and are measured in package 8. Circuits 1 and 2 are the second stage, so this criterion is half met |
| The indexer reads across past epochs without missing a boundary | Packages 1 and 2, tested on recorded mainnet answers |
| One transaction within the CPI depth limit | Measured in package 8 and written down |
| Binaries and perps settle end to end | Packages 3 to 5, on a local SVM and a local validator, then devnet by Ben's steps |

- **Not in it:** options, strategy vaults, margin shared across products, the single-protocol
  revenue markets, any index in dollars, three independent attestors, a challenger's bond, the
  binary inside the ring, sealed sizes, and everything of mainnet.

## 7. The work, in order

Each package ends with production code, a test for every change and the checks of `CLAUDE.md`
passing. Nothing is committed until Ben says so.

| # | Package | Done looks like | How it is tested | Needs |
| --- | --- | --- | --- | --- |
| 0 | The cards and the decisions | Four cards Ben has read, and section 9 answered | none: documents | Ben |
| 1 | The reader | Readings of all three measures kept with their hashes. No path that sends | `pytest` on recorded mainnet answers, and a test of the list of read methods | 0, questions 1 and 2 |
| 2 | The index, the calibration and the price file | Index values that replay to the same hash. A calibration report of measured figures. A price file the publisher accepts | `pytest`: the EMA and the collar against a cases file, a missing reading, an epoch boundary, a replay | 1 |
| 3 | The cap | The curve held at the cap in all three copies. Weather fills unchanged | the fill cases, Kani and Z3 for the cap (`program/verify-core.sh`), `cargo test` in `maker` and `program` | question 8 |
| 4 | `program/kpi` | Index accounts, observations, the EMA on chain, a binary and a range contract, entry by signed quote, settle, claim, refund | a local SVM: each instruction, each refusal, the same cases file as package 2, Kani for the three properties | question 7 |
| 5 | The services | A second instance of the perps services on the KPI price file. `kpi-attest` posts observations. `kpi-rfq` quotes and the house prices a binary | a local validator, end to end as section 6 lists. The binary's pricing rule backtested on history | 2, 3, 4 |
| 6 | The screen | `site/zkpi` as in section 5.6 | `node --test site/test/`, and the page tried in a browser on a local validator | 4, 5 for the shapes |
| 7 | The deploy and the runbook | `deploy/zkpi` and `docs/zkpi_devnet.md`, with every command and its `cd` | `pytest` on the scripts and units, as `tests/test_deploy_ring.py` does | 5, 6, question 14 |
| 8 | The ring for KPI perps | A localnet run of the ring on the three perps, with compute units, bytes and CPI depth written down | `rings/run-tests.sh` with a KPI listing | 3 |

What can run at the same time: packages 3 and 4 beside 1 and 2, once their questions are
answered. Package 6 beside 5, once package 4 fixes the shapes. Package 8 beside 5 to 7.
Packages 1 and 2 are a chain, and 7 comes last.

Done for the first stage: this plan approved, the reader and the index tested on recorded
Solana data, the contracts tested on a local SVM, the screen tested, and the deploy steps
written for Ben to run.

## 8. What can go wrong

- **A reading that cannot be retaken.** Supply is readable only now. The reader takes several
  an epoch, and the card says what the index does when an epoch has none.
- **A trader who sees the next step first.** Each index moves on public data, so the next
  value can be worked out before it is posted. The published roll takes the expected part out,
  and the maker's guard widens the price around the posting, as it does around a forecast.
- **A participant who can move the number.** Tips and fees can be recycled at a cost. The
  specification's limits on open interest for such markets are not built: on devnet the
  house's inventory limit and the limits for each trader stand in for them.
- **A wrong value posted.** The challenge window, the kept inputs and the replay are the
  defence. On devnet the attestors are ours, and the page says so.
- **The name.** "zKPI" says zero knowledge. On the public path nothing is hidden, and in the
  ring as built a position's terms are public. Each page says which it is.

## 9. Questions for Ben

Each is asked once. My proposal is in brackets.

1. **Reading mainnet.** May a program with no key read Solana mainnet's public state, from
   the Mac and from the host, sending nothing? And through which RPC: Solana's public one, or
   the Helius key you hold? [Yes, and Solana's public one, at about 30 requests a day.]
2. **History.** The calibration needs past epochs. Trillium asks for a printed credit under
   CC BY 4.0, and Jito's API has terms I could not read. Which may we use? [Trillium, with its
   credit on the page, and the chain's own values from the day the reader starts.]
3. **The step.** One observation an epoch (432,000 slots, about 25 hours now) and an EMA over
   seven of them, in place of the specification's 216,000 slots, which is no longer a day?
   [Yes.]
4. **The collars.** The specification's collars for JITO-MEV-PERP and SOL-REV-PERP do not
   hold today's values. May package 2 set all three from measured history, at twice the
   observed range, for you to approve with the calibration report? [Yes.]
5. **The binary.** A weekly over and under on the burn, on tips, or the specification's
   SOL-FEES-7D from Trillium's figures, which we could not replay ourselves? [The burn.]
6. **A second instance.** zKPI's perps on a second deployment of the perps program with
   collateral, at a new devnet address with its own platform, house, keeper and relayer keys
   and its own test mint or the present one? Or listed on the weather instance? [A second
   instance, the present test mint.] You make every key.
7. **A new program.** `program/kpi`, with the accounts and instructions of section 5.4. Its
   interface would come to you written out before it is built. [Approve the direction.]
8. **The cap.** A change to the fill rule in its three copies, and so to contract two of
   `docs/maker_stack_spec.md`. [Approve, with the design of where the cap is kept.] Contract
   one, the event log, is not changed by anything here.
9. **Funding.** The roll with funding at each step, as built, in place of the specification's
   hourly funding, until there are three makers? [Yes.]
10. **Fees and margin.** Test-token fees of 8 basis points on perps and 15 on binaries, as the
    specification models, and margin of 20% and 5% of notional where the measured move allows
    it? [Yes. No fee is charged to anyone in real money, and no rebate is paid.]
11. **Privacy.** For the first stage: the ring as built, which hides who and states the
    position, with gnark? Or the specification's model, sealed size and terms on the Default
    Ring with XARK, which is a larger build that starts from `docs/shielded_fills.md`? And may
    the public path go up first, saying that it is public? [The ring as built, and yes.]
12. **Attestors.** One attestor key on the host for the devnet test, named as ours, or three
    keys that are all ours? Either is a new devnet key on the host, which needs your word as
    the earlier four did. [One, with the program built for two of three.]
13. **Signed quotes.** A quoting key of the house on the host signs each binary's quote. That
    is a new use of a devnet key. Perps stay on the public curve in the first stage. [Yes.]
14. **The subdomain.** `zkpi.whether.market` needs a DNS record at Cloudflare and a
    certificate on the host. Both are yours. On the same host, 37.27.223.56? Unlisted, as the
    weather site is? [The same host, unlisted.]
15. **The devnet RPC.** The weather services use about 19,000 of Helius's 33,000 free credits
    a day. A second set of services may not fit beside them. The same key, Solana's public
    devnet RPC, or a second account? [Solana's public devnet RPC first, and measure.]
16. **What the documents say that the rules forbid.** Mainnet, real collateral (JitoSOL,
    tokenized T-bills), fees and rebates in real money, an insurance fund seeded with real
    money, named funds and validators as counterparties, a revenue forecast, an audit and a
    ceremony, and the word "launch". None is built or implied in the first stage, and none
    appears on the site. Tell me if any of that is to change.
17. **The licence and the law.** Contracts on financial figures, pooled vaults and an open
    venue are regulated in most places, as the deck's own example of Cboe says. That side is
    yours. Nothing here is a step toward it.

## 10. After the first stage

Not planned in detail, and each needs its own decisions: the binary inside the ring (the
specification's circuits 1 and 2), sealed sizes, a quote on request for perps with a mark from
three makers and hourly funding, three independent attestors with a challenger's bond, options
(circuit 5), strategy vaults, margin shared across products and with the weather markets, the
single-protocol revenue markets of the specification's first slate, and indices in dollars.

## 11. Since the approval

Built and tested on 28 November 2026, not committed:

| Package | What is there | Tests |
| --- | --- | --- |
| 0 | `configs/zkpi/cards.yaml`, the four cards, and `docs/zkpi_cards.md`, written from it | `tests/test_zkpi_cards.py` |
| 1 | `zkpi/rpc.py`, `store.py`, `read.py`: the reader. `python -m zkpi read` | `tests/test_zkpi_rpc.py`, `test_zkpi_read.py`, on the answers mainnet gave that day |
| 2 | `zkpi/observe.py`, `index.py`, `replay.py`, `history.py`, `calibrate.py`, `fair.py`. The calibration is `docs/zkpi_calibration.md` | the other `tests/test_zkpi_*.py`, and `program/services/tests/zkpi_prices.rs`, which reads the price file with the services' own parser |
| 3 | The cap, in `program/core`, `wat/impact.py` and `maker/whether-fill`, kept in a market's terms by `program/collateral` and carried by `program/services` from the price file to the listing | 1,200 shared fills (`tests/fixtures/zkpi/fill_cases.json`) in all three copies, the core's random tests, four Kani harnesses and four lemmas, the program's and the services' tests on a local SVM |
| 4 | `program/core/src/kpi.rs`, the rules, and `program/kpi`, the program | the cases of package 2 in the core, eight Kani harnesses and two lemmas, and `program/kpi-tests`: thirteen tests on a local SVM |
| 5 | The services: the cap and a fee as a share of notional for the perps' second instance, `zkpi/binary.py` and `zkpi/chain.py`, and `kpi-setup`, `kpi-attest` and `kpi-rfq` in `program/services`. `docs/zkpi_services.md` | `tests/test_zkpi_binary.py`, `test_zkpi_chain.py`, `program/services/tests/kpi.rs` on a local SVM and `kpi_localnet.rs` on a local validator, with the backtest in `docs/zkpi_binary.md` |
| 6 | The screen: `site/zkpi`, the board and the terminal's page in this test's words, `zkpi/publish.py`, and `program/run-zkpi-demo.sh` (`docs/zkpi_services.md`, section 7) | `site/test/zkpi-model.test.mjs` and `zkpi-page.test.mjs`, `tests/test_zkpi_publish.py`, the whole instance on a local validator (`kpi_localnet.rs`), and both pages tried in a browser on it |
| 7 | The deploy and the runbook: `deploy/zkpi` (its own nginx site, release folder, users, eleven units, a reader's job on a three-hour timer, a build, a deploy with the release guard, install, check, TLS and data copy) and `docs/zkpi_devnet.md`, every command in a block of its own with its `cd`. Not run on the host or on devnet | `tests/test_deploy_zkpi.py`, 38 tests: units against the programs' own options, the scripts parsed, the reader's job and the price file's logging run, nothing of the weather instance named |
| 8, in part | The ring program, its client code and its service read the terms of a market with a cap, and the service's quote carries the cap as a fill on chain does | the ring's own unit tests. The run on a localnet with its compute units, bytes and CPI depth is not done: this checkout has no proving keys for the ring's circuits |

Ben approved the two designs of `docs/zkpi_program.md` on 28 November 2026 ("Approve both"):
the cap (package 3) and `program/kpi` (package 4). Its section 4 says what is built and
where the build differs from the text he approved. He confirmed the one difference that
was his to decide the same day ("Yes, keep it"): a maker's update is not held to a cap when
it lands, because it does not name its markets' terms, and a fair value outside the collar
fills nothing instead.

**The front-end spec of 28 November 2026.** Ben gave a build spec for the front end that day,
with a design system and a simulated demo. It describes seven routes. The first stage's
programs back two of them, Earnings Friday and Perps, and the board follows the spec there
(`docs/zkpi_services.md`, section 7). The rest waits on what is not built or not decided:

| The spec asks for | In the first stage | Why |
| --- | --- | --- |
| Sealed and revealed figures, and the "Others see" and "You see" switch | Not built. The page says once, where a visitor confirms, that everything is public | Positions on this page are public. The ring for the perps is package 8 and the binary's circuits are a second stage |
| Start (goals and sized plans), Options, Strategies (vaults and combos), Makers | Not built | No program for options or vaults is in the plan, and the house is the one maker |
| Portfolio, alerts, Simple and Pro on the board | The board shows what an address holds in the contract. The terminal has its own positions table and its Simple and Full switch | One page for both, and alerts, need the two services read together |
| A wallet adapter and "Connect wallet" | The browser makes the key and the test's service pays the fee | The pattern Ben approved for `site/perps`. The spec lists key management as open |
| A simulated data layer first, labelled as sample data | Not built. No sample figure is shown | The rule that a figure on screen is measured or is not shown. It is Ben's to relax |
| Prices in cents, and dollars | Prices in test USDC to six places | The tokens are worth nothing, and the page checks a quote against the price shown to the last digit |
| A quote good for 30 seconds | About a minute | The cards set 150 slots (`binary.quote_slots`) |
| Hourly funding, 5x leverage, three attestors of which two sign | Funding with the roll once an epoch, the margins the calibration gives, and the attestors the instance is set up with | Sections 9 and 11 of this plan, and `docs/zkpi_program.md` |
| TypeScript and React (a suggestion) | Plain files, tested under Node | Section 5.6, as approved |

What was found on the way, each stated once:

- **The step is an epoch, so the unit is too.** The burn and the tips are in SOL an epoch
  of 432,000 slots, which is twice the specification's 216,000. The burn index stood at 427
  SOL an epoch and the tips index at 1,478 on epoch 1098.
- **The staking return is annualised by the epoch's real length,** from the chain's own
  clock sysvar, and not by a nominal 365 epochs. It stood at 5.04% on epoch 1098. Section
  4.2 gave both figures and said the card would choose.
- **The burn is very nearly the fee part alone.** Between two supply readings the fall was a
  whole number of 2,500-lamport signatures plus 10 lamports, and between two others plus 16.
  So Trillium's history, which is signatures times 2,500, measures nearly the same thing.
- **The collars** are 0 to 2,400 SOL an epoch for the burn, 0 to 11,000 for tips and
  4.1% to 7.2% for the staking return. A floor of zero is no floor. Ben approved all
  three on 28 November 2026 ("Approve collars"), before any market was listed, and each card
  now marks its collar approved. A market keeps the cap it is listed with.
- **Two markets move too much for 5x.** The burn index moves 2.6% of itself in a step and
  tips 3.8%, against the 1% the margin rule assumes. Under the rule Ben approved, initial
  margin is then 52% of the index for the burn and 77% for tips, which is under 2x. The
  staking return keeps 20% and 5%. This is the specification's own outcome for a market that
  fails its margin test.
- **Today's rules are 34 epochs old.** Votes stopped being transactions at epoch 1064, and
  the burn fell to a third. Every move above is measured on those 34 steps.
- **The roll helps one market.** Expecting the next observation to equal the last cancels
  16% of a step of the staking return, and makes the burn and tips harder to see coming. So
  the price file publishes a roll for the staking return only.
- **A fee of 8 basis points cannot be set for all three with one number of the kind the
  numbers file held.** Its fee was a share of the margin move, and the margin move is a
  different share of the index in each market. The numbers file now takes the fee as a share
  of notional instead (`fee_of_notional`), which is the first piece of package 5.
- **The binary's price can be picked off by a taker who sees the next observation.** The
  rule prices from whole epochs and scores 0.069 against 0.25 for a price of a half
  (`docs/zkpi_binary.md`). A taker who knows the next epoch's observation takes about a fifth
  of the payout on each unit they choose, whatever the half spread. Anyone can read the burn
  of the epoch in progress, so the real figure is between nothing and that. The rule does
  not read the epoch in progress.
- **A contract's window may begin before it is listed,** because the card names the window
  by its Friday. The chain's index must then hold the window's observed epochs, so an index
  is listed from the epoch before the first contract's window.
- **The maker needs the price file logged, and logged every run.** No command did it for the
  zKPI file. The reader's job does it after each run in which the reader finished
  (`deploy/zkpi/log_prices.py`), since the maker's update goes stale after 72,000 slots and it
  pauses every market after 18 hours with no file. It belongs in `python -m zkpi publish`.
- **Nothing listed the week's contract by itself.** A timer runs `kpi-setup list-contracts`
  every three hours with the platform's key. Ben chose to keep it on 28 November 2026 ("Keep
  the timer").
- **The quote service's own paying key is a seventh key on the host,** which no question of
  section 9 asked about. Ben allowed it on 28 November 2026 ("Yes, add it"). It holds devnet
  SOL only.
- **The insurance fund's target is not set for this instance,** and the numbers file carries
  no `fund` group, so the fund takes nothing. Ben decided on 28 November 2026 that it waits
  ("we will look at the insurance fund once we are running a working market").
- **Limits for paper trading.** The same day Ben asked for limits a visitor can paper trade
  with. The relayer's faucet gives 5,000 test USDC at a time, the margin of 25 lots, to an
  address every ten minutes, and the house's pools are 500,000 for the perps and 100,000 for
  the binary (`docs/zkpi_devnet.md`, section 1). The house's own bound of 20 lots net a
  market is a setting of its risk on the cards, and Ben chose to keep it ("Leave it at 20").
- **The reader asks about 36 requests a day** on a three-hour timer, not 30: four a run, and
  six more once an epoch.

