# zKPI, the second stage: the first slate, options and vaults

Version 0.1, 29 November 2026. A plan for Ben to approve. Nothing in it is built. It follows
`docs/zkpi_plan.md`, whose first stage is live on devnet since 29 November 2026
(`docs/zkpi_devnet.md`, section 17), and the same two documents: the specification and the
front-end spec. Devnet only, test tokens only, and Ben makes every key and runs every deploy.

On 29 November 2026 Ben said the front end "is a good first version but we need to continue
building out all of the markets needed for a solid demo", and decided two things:

- **The source for protocol revenue** is each protocol's fee accounts, read through Solana's
  public RPC ("Fee vaults by RPC"), and not a third party's API.
- **The scope** is the specification's first slate with options and vaults ("Add options and
  vaults").

## 1. In short

- **Four of the first slate's twelve markets are live or close to it.** The three perps on
  Solana's own figures, and the weekly burn binary in place of SOL-FEES-7D.
- **Eight markets need a protocol's revenue,** and one, FUND-IDX-PERP, is arithmetic on
  three of them. Read from balances alone, Axiom, fomo and part of Raydium can be
  measured, and Pump.fun, Jupiter and BONK.fun cannot. A sample of blocks gives an estimate,
  which Ben will not settle on. What can be counted exactly is what each protocol collects,
  at the account it collects into. Section 3.10.
- **A balance has no past, and a transaction has.** A balance can be read only at the time.
  An account's transactions can be read back, so a measure counted from them has a history.
  Section 4 is the rule for a market on a short history, where one is still needed.
- **Options fit the contract program** as one more kind of contract, a payout that rises in
  a straight line between two levels. Section 5 is the design.
- **Vaults are a new program,** `program/vaults`. Section 6 is the design.
- **The screens** of the front-end spec that these back are Options, Strategies and
  Portfolio. Section 7.
- **The order** is section 8, and the questions are section 9.

## 2. The markets

A step is an epoch, as in the first stage, so a window is a number of epochs. Seven epochs
are about seven and a half days and 28 are about 30 days. A ticker says so: `7E`, `28E`.

| The specification's market | Here | Kind | Measured from | State |
| --- | --- | --- | --- | --- |
| SOL-APY-PERP | SOL-APY-PERP | perp | Solana's sysvars and Jito's tip accounts | live |
| JITO-MEV-PERP | JITO-MEV-PERP | perp | Jito's tip distribution accounts | live |
| SOL-REV-PERP | SOL-REV-PERP | perp | the fall in total supply | live |
| SOL-FEES-7D | SOL-BURN-7E | over and under | SOL-REV-PERP's observations | live, lists by its timer |
| SOL-FEES-7D | SOL-FEES-7E | range of three | the fee rewards of sampled blocks, section 3.7 | to build, question 3 |
| PUMP-FEE-PERP | PUMP-FEE-PERP | perp | no source yet, section 3.4 | waits on question 1 |
| JUP-FEE-PERP | JUP-FEE-PERP | perp | no source yet, section 3.5 | waits on question 1 |
| FUND-IDX-PERP | FUND-IDX-PERP | perp | PUMP-FEE-PERP, JUP-FEE-PERP and SOL-REV-PERP, each over its value on a base epoch, times 100 | waits on question 1 |
| PUMP-REV-30D | PUMP-REV-28E | over and under | PUMP-FEE-PERP's observations | waits on question 1 |
| JUP-REV-7D | JUP-REV-7E | over and under | JUP-FEE-PERP's observations | waits on question 1 |
| RAY-REV-30D | RAY-REV-28E | over and under | the USDC paid to Raydium's treasury, section 3.3 | to build |
| AXIOM-FOMO-7D | AXIOM-REV-7E and FOMO-REV-7E | over and under, two contracts | Axiom's fee wallets in SOL, and fomo's fee account in USDC | to build |
| LAUNCH-SHARE-7D | LAUNCH-SHARE-7E | over and under | Pump.fun's share of Pump.fun and BONK.fun | waits on question 1 |
| Options | calls and puts on JITO-MEV, PUMP-FEE, SOL-APY and FUND-IDX | option | the index's observations over the option's window | to design, section 5 |
| Vaults | the four of the specification's section 4.5 | vault | the perps and options above | to design, section 6 |

A protocol market is in the token its fees arrive in, SOL or USDC. The specification's
dollar indices need a price feed, and its decision 5 prefers SOL where it can be had. FUND-IDX mixes its parts without a price,
as the specification says, since each is divided by its own value on a base epoch.

## 3. What each protocol pays its fees into

A search of public sources on 29 November 2026 found the accounts below, and each was
then read on Solana's public RPC, sending nothing. The pointers were the fee adapters in
DefiLlama's open repository on GitHub and Raydium's own documents. A pointer only names an
address: what is said of each account here is what the chain showed. I read eight of them
again myself, three times over five minutes, and they agree. None of it is yet a card.

### 3.1 Axiom: measurable

- 20 fee wallets hold native SOL, 16 of them active, each rising by 1.5 to 2.2 SOL in ten
  minutes: about 4,200 SOL a day together.
- Each is emptied about every 20 minutes. Read once a minute, the count loses a few percent.
- It is the fees paid on Solana before cashback and referrals, and nothing of other chains.

### 3.2 fomo: measurable

- One USDC account, `HrTf9CzXR1dRH4Sof5QrpmGWwpwAf3qZzwCsEjQpXcSq`, held 1,702,018 USDC and
  rose by about 100,000 a day. No withdrawal was seen.
- It is the part paid in USDC on Solana. Its fees on other chains do not arrive here.

### 3.3 Raydium: measurable in part

- Two USDC accounts of Raydium's treasury, `CHynyGLd4fDo35VP4yftAZ9724Gt49uXYXuqmdWtt68F` and
  `FS3HipLdf13nhaeN9NhRfGr1cnH84GdNEam3WHhUXVYJ`, take the treasury's share about hourly.
  Raydium's documents say that share is 4% of the swap fees of its newer pools.
- The larger part, 12% of swap fees, buys RAY back and arrives in RAY. It is left out: a
  figure in RAY and one in USDC cannot be added without a price.
- LaunchLab's fees are collected in rare batches and are left out.

### 3.4 Pump.fun: not measurable this way

- Eight fee recipients take SOL, wrapped SOL and USDC, with about 20 transactions a second.
- They are emptied every few minutes. In my own readings one fell from 1.89 SOL to 0.10
  inside two minutes. Read once a minute, the count would lose a large and uneven part of
  what arrives.
- The exact figure would need every emptying transaction read as well, which is thousands
  of requests a day, and where the money goes next is not yet traced.
- The specification's fee vault "6E8..." was not among the accounts found.

### 3.5 Jupiter: not measurable this way

- Its fees arrive in any token across more than 100,000 token accounts, and its perps' fees
  stay inside the pool.
- One thing can be read: the JUP its buyback account holds,
  `DpVH8xQZ4aapxwZ6KW9nuEUs9zEePa8HQvXny9Ajj93T`, which rises in batches. That is JUP bought
  back, in JUP. It is not revenue.

### 3.6 BONK.fun: not measurable this way

- Its fees sit across more than 6,000 token accounts in several tokens and are claimed out
  all day. So LAUNCH-SHARE-7E, which needs it, has no source here.

### 3.7 Solana's fees, for SOL-FEES-7E

- No account adds up the network's fees. A block's fee reward, the base fee's unburned half
  and every priority fee, is in the block itself.
- The public RPC serves a past block's reward in an answer of 385 bytes, and did so for a
  block five epochs old.
- **Proposed:** the measure is the fee rewards of every 500th slot of an epoch, times 500.
  A slot with no block counts as nothing. That is 864 requests an epoch, anyone can ask the
  same slots and get the same figure, and past epochs can be read back as far as the RPC
  keeps blocks. Trillium's kept totals check it. It is an estimate of the whole, within
  about 3% an epoch by my rough reckoning from four blocks, which the build measures
  properly before a card is written.

### 3.8 What this leaves

| Market | By RPC alone |
| --- | --- |
| AXIOM-FOMO-7E | two contracts, one in SOL on Axiom and one in USDC on fomo, since the two cannot be added without a price |
| RAY-REV-28E | on the treasury's USDC share only |
| SOL-FEES-7E | on the sampled blocks |
| PUMP-FEE-PERP, PUMP-REV-28E | no honest measure yet |
| JUP-FEE-PERP, JUP-REV-7E | none, unless the market is renamed to what can be read: JUP bought back |
| LAUNCH-SHARE-7E | none |
| FUND-IDX-PERP | none as specified, since two of its three parts are Pump.fun and Jupiter |

The two protocols a demo leans on most are the two that cannot be read this way. Question 1
is what to do about it.

### 3.9 What the published figures read, and reading it ourselves

Ben asked on 29 November 2026 what the third parties' figures look at, and said: "I want
every figure to come from the direct L1 as much as possible". Their code is public, and I
read it that day:

| Figure | What it is made from |
| --- | --- |
| Pump.fun | the trade event the Pump program writes into every trade's log, which states the fee, read through Dune's tables of decoded transactions. PumpSwap the same. Before November 2025, transfers into the fee wallets |
| Jupiter | for 2026, Jupiter's own statistics API, which is not the chain. Before that, transfers into its fee accounts at each swap, through Dune. Its perps from the program's own fee events. Buybacks from transfers of JUP into the buyback account |
| BONK.fun | transfers into its two fee wallets, and its own API for how the total is shared out |
| Raydium | Raydium's own API of pools and their fees, with the documented shares applied. Not the chain |
| Axiom, fomo | transfers into their fee wallets, through Dune. fomo's other chains from its own table |

So most of it is the chain's own data: the transfers and the program logs inside
transactions. The third party is the indexer that has read every block. Jupiter's 2026
figure and Raydium's are a protocol's own numbers.

Reading it ourselves:

- **Pump's programs keep no running total.** Each has a volume account in its own state,
  which I read on 29 November 2026: both are empty.
- **Reading every block is out of reach** on a free RPC: about 400,000 blocks a day of two
  to four megabytes each.
- **Reading a fixed sample of whole blocks is in reach.** The public RPC served whole blocks
  of 1.5 to 3.7 megabytes in about a second, the oldest of them 40 million slots back, which
  is about 100 days. Each held 2 to 12 Pump trades, 12 to 66 PumpSwap trades and a few of
  Jupiter's and Raydium's. LaunchLab, which BONK.fun runs on, and Jupiter's perps showed in
  one block of five.
- **Proposed, and not taken up (section 3.10):** one reader of sampled blocks for every
  protocol. An epoch's observation is
  the fees found in every 500th slot's block, times 500: Pump's from its trade events, the
  others from the transfers into their fee accounts that the block itself states. The first
  slot of the sample is taken from the hash of the epoch's last block, so nobody knows in
  advance which blocks count. Anyone can ask the same blocks and get the same figure, and
  the past 100 days or so can be read back, so these markets have a history after all.
- **It is an estimate of the whole,** and how close depends on how many trades a protocol
  has: close for Pump.fun, which is in every block, and loose for LaunchLab and Jupiter's
  perps, which are not. The build measures the error for each on the 100 days before a card
  is written, and a denser sample is the remedy where it is too loose.
- **What stays out of reach:** Jupiter's swap fees in tokens other than SOL and USDC, which
  need a price for each token, and anything a protocol earns on another chain.

### 3.10 Exact figures: count at the point of collection

Ben answered the sampled blocks with "Yes, sampled blocks", and then, the same day: "I cant
use an estimate for a settlement, it needs to be exact". So the sample of section 3.9 settles
nothing, and no reader of it is built.

A figure is exact when every transaction behind it is read. That cannot be done where the
fee is paid, since those accounts see up to a million transactions a day. It can be done
where the fees are collected, since those accounts see few. Each transaction states the
account's balance before and after it, so the sum is exact, anyone can read the same
transactions and get the same figure, and the past can be read back the same way. What I
found on 29 November 2026, counting the last 1,000 transactions of each account:

| Protocol | The account, and what is counted | Transactions a day | State |
| --- | --- | --- | --- |
| Raydium | USDC paid into its two treasury accounts, `CHynyGLd4fDo35VP4yftAZ9724Gt49uXYXuqmdWtt68F` and `FS3HipLdf13nhaeN9NhRfGr1cnH84GdNEam3WHhUXVYJ` | 24 each | exact |
| Raydium | RAY paid into its buyback account, `E5BMFn1mzTGuFWzNHZ7cybWfzetmqhFKS7SM91N5WePU` | 24 | exact, in RAY |
| Jupiter | JUP paid into its buyback account, `DpVH8xQZ4aapxwZ6KW9nuEUs9zEePa8HQvXny9Ajj93T` | 215 | exact, in JUP |
| Pump.fun | SOL and wrapped SOL that its fee program moves out of the eight fee recipients into their collector, `C1oVomP6h1TbAyP9KETVFFhgVYXw2KrUsnLvwDQSC5r9`. I watched it take 32.78 SOL from all eight in one transaction. It collects USDC the same way, counted apart | 2,900 | exact |
| Pump.fun | SOL that the fee program pays into the buyback wallet, `2ifjKjqtETDeHXKsrRxeKWUuwUtXxNS4HepT6eftj6Qz`, or the PUMP that wallet then buys | 4,300 | exact |
| Axiom | SOL its fee wallets send to their collector, `F8g3GFfCCaZjDfSAUAW3oESposRCKnf7mom7vW7mJ1VB`. I watched one wallet send it 2.39 SOL and keep 0.01 | 1,700 | exact |
| fomo | its USDC account sees 419,000 transactions a day and its owner 55,000 | too many | not exact yet |
| BONK.fun | its platform wallet sees 1,300 a day, and the 30 I read were all payments out through the launchpad's program by many signers. What they are is not established | 1,300 | not established |
| Solana's fees | the priority fees are in every block, about 400,000 a day, which is above the public RPC's limit for one kind of request | too many | not exact |

Three things follow, and they are Ben's to weigh:

- **What is counted is what the protocol collects, not what its users pay.** For Pump.fun
  the collector takes the whole of what its eight fee recipients hold, so that measure is
  its fee in SOL. For Jupiter it is the part spent on buying back its token, which the
  public adapter says is half of its revenue. That policy is Jupiter's and can change. A
  market is named for what is counted: "SOL collected by Pump.fun", "JUP bought back".
- **A collection lags the fee** by minutes for Axiom and Pump.fun and by about an hour for
  Raydium and Jupiter. Over a window of seven epochs that is small, and it is the same
  every time.
- **The burn stays the measure of Solana's fees.** SOL-BURN-7E is exact already, from two
  readings of the supply. A range of three on the burn can stand in for SOL-FEES-7E.

## 4. A market with no past

The first stage calibrated each index on 219 epochs of kept history. A protocol's fee
account has no such history that this reader can make: the chain does not serve a balance
as it stood at a past slot. So:

- **The reader samples.** A new service reads every listed fee account's balance in one
  request, once a minute: 1,440 requests a day on Solana's public RPC, beside the 36 of the
  present reader. Each answer is kept under its hash, as every reading is.
- **An observation is the inflow of an epoch:** the sum of the rises in balance between one
  sample and the next, over the epoch's samples. A fall is a withdrawal and counts as
  nothing, which is the specification's "inflows only". The fees that arrived in the same
  minute as a withdrawal are lost to the count, so the figure is a little low. Section 3
  says how often each account is emptied.
- **An epoch with a gap has no observation.** If two samples in a row are more than ten
  minutes apart, the epoch is left out, and the index stands as it was, as the first stage's rule
  for a missing epoch says.
- **Nobody can replay it from the chain later.** They can replay it from the kept answers,
  whose hashes the attestor posts. That is the same as the supply readings behind the burn.

A market is then listed on what there is, and says so on its card:

- **A perp** after 7 observed epochs, with a floor of nothing, a cap of five times the
  highest observation, and a margin move of the larger of the measured move and a tenth of
  the index. That is 2x at most until the history is longer. The card says "provisional, on
  N epochs". The collar is Ben's to approve before each is listed, as the first three were.
- **A binary** after 14 observed epochs for a window of 7, and after 28 for a window of 28.
  Its level is the median of the sums the history gives, as the card of SOL-BURN-7E says,
  over as many epochs as there are up to 28. The house quotes no price until the rule has
  its 20 past cases, so a first contract may be listed with nothing offered on it.
- **Nothing is shown before it is measured.** A market that waits is on the board with the
  count of epochs it has and the count it needs, and no figure.

So the first contract on Axiom, fomo or Raydium opens about fifteen days after the sampler
starts on the host, and a monthly one about thirty. Question 2 is the alternative: a third
party's history for the calibration only. A market that question 1 gives a published
source has that source's history and does not wait.

## 5. Options: a change to `program/kpi`

A design for approval. Nothing is built.

### 5.1 The rule

An option is one more kind of contract on an index: **a slope**. It has two levels, a low
and a high, and a window of epochs as a binary has. Its value is the sum of the window's
final observations, as a binary's is. Each unit holds exactly 1.00 test USDC in the escrow,
as a binary's does, and at settlement the unit is split:

    share  = (value held between low and high - low) / (high - low)
    the high side is paid 1.00 * share, rounded down to the mint's smallest unit
    the low side is paid the rest

- **A call struck at K** is the high side of the slope from K to the index's cap. It pays
  nothing at or below K and the whole unit at the cap.
- **A put struck at K** is the low side of the slope from the index's floor to K.
- **The other side of each** is the writer's. A taker may take either side of a quote, so a
  taker can write a covered option as well as buy one. Whoever writes locks the whole of
  what the option can pay, since the unit is fully backed.
- **The window's mean is what an option settles on,** the sum over the count, since the
  levels are stated for the sum. It is not the 7-step average. The specification allows
  either ("the attested 7-day EMA or slot window index"). The mean of a window is what the
  program can already count, epoch by epoch, with no change to an index's account.
- **A straddle and a strangle** are a call and a put entered in one transaction. A stress
  put is a put struck well below the index. None needs a rule of its own.
- **The fee** is the lower of 15 hundredths of a percent of the unit and a tenth of the
  premium, as the specification's decision 8 says.

### 5.2 What changes in the program

| Where | The change |
| --- | --- |
| `program/core/src/kpi.rs` | a contract's kind (levels or slope), the split of a unit, the option's fee, and a window of up to 32 epochs in place of 16, since 28 epochs make the monthly contracts. An index still keeps 16 final observations, so a contract must be counted within 16 epochs of each one, which the attestor's service does |
| `program/kpi` | `ListContract` takes the kind and a number, so that an index and a last epoch can hold a chain of strikes: the contract's seeds become `["contract", index, last_epoch, kind, number]`. `Claim` pays both sides their part of a slope. Nothing else changes, and a binary or a range listed before keeps its address and its rule |
| the proofs | the split never pays more than the unit, the two parts make exactly the unit, and a refund is unchanged: Kani, as the entry and the claim are proved today |
| `zkpi/` | the house's price of a slope, from the same past cases as the binary's price, measured on history in a report as `docs/zkpi_binary.md` is |
| `program/services` | `kpi-setup` lists a chain: this Friday, next Friday and four weeks on, seven strikes around the index, calls and puts. `kpi-rfq` quotes a slope |

The program on devnet is upgraded in place by its upgrade authority, which is Ben's
deployer key. Its accounts keep their layout: a contract's account is 72 bytes of which
bytes 11 to 15 are unused today, and the kind and the number go there.

### 5.3 What it leaves out

Margin for a writer (every option here is fully backed), American exercise, an option on a
dollar index, selling an option back before it settles, and the specification's circuit 5.

## 6. Vaults: a new program, `program/vaults`

A design for approval. Nothing is built.

### 6.1 What a vault is

A vault holds test USDC and runs one published rule on the perps program and the contract
program. It has no manager and no key over its money: its rule is fixed when the platform
creates it.

| Account | Seeds | Holds |
| --- | --- | --- |
| Vault | `["vault", number]` | its rule and the rule's numbers, its cap, shares outstanding, the value of a share at the last settlement, the epoch of that settlement, what waits to come in and to go out |
| Authority | `["authority", vault]` | an address with no data: the vault's trader in the perps program and its taker in the contract program |
| Cash | `["cash", vault]` | a token account: the vault's test USDC that is not margin |
| Waiting | `["waiting", vault]` | a token account: deposits asked for and not yet taken in |
| Holding | `["holding", vault, owner]` | one depositor's shares, the deposit they wait with, the shares they have asked to take out |

| Instruction | Signed by | What it does |
| --- | --- | --- |
| `Create` | the platform | a vault with its rule, its numbers and its cap |
| `AskDeposit`, `CancelDeposit` | the depositor | test USDC into the waiting account, or back out of it before the settlement |
| `AskWithdraw` | the depositor | marks shares to be paid out at the next settlement |
| `Settle` | anyone | once a week's epoch is final: works out the vault's value from its cash, its margin and its positions at the index, never at the mark, sets the value of a share, takes the waiting deposits in at that value, and pays withdrawals at it. If withdrawals are more than a quarter of the value they are paid in proportion and the rest waits a week |
| `Rebalance` | anyone | trades the vault toward what its rule says, through the perps program or the contract program, signed by the vault's authority. It refuses a perp fill more than 1% from the index, and any size or side the rule does not give |
| `Pay` | anyone | sends a settled withdrawal to its owner |

Positions here are public, so a vault hides nothing: its page says who holds what. The
specification's sealed shares need the ring.

### 6.2 The four rules

| Vault | Rule | Needs |
| --- | --- | --- |
| Validator Yield Lock | short SOL-APY-PERP for as many lots as the vault's value buys at 1x, set again each epoch | the perps as they are |
| Solana Fundamentals Index | long FUND-IDX-PERP at 1x, set again at each weekly settlement | FUND-IDX-PERP |
| MEV Premium Harvest | each week writes a JITO-MEV call one strike above the index and a put one strike below, by taking the writer's side of the house's quotes, fully backed | options |
| Revenue Floor | buys a 28-epoch PUMP-FEE put and buys the next as it settles, spending at most 2% of the vault's value on premium each time | options and PUMP-FEE-PERP |

- **At 1x a perp vault's margin is its whole value,** so it is liquidated only if the index
  moves by the vault's whole value. The yield lock's loss is bounded by the cap of 7.2%. The
  build checks that bound against the keeper's rule before the vault is offered.
- **The perps program lets a program's address trade.** A fill checks only that the trader
  signed, and an address derived by the vault program signs through a call, as the tranche
  fund's authority does for its vault receipts. Whether such an address can also pay the
  rent of a position's account is checked on a local SVM first, and if the perps program
  must change, that change comes to Ben written out.
- **A vault trades the house's public curve** for a perp, and the house's signed quote for
  an option. The specification's three makers are not in this stage.
- **The crank's time** is the keeper service's choice, inside two hours of the settlement.
- **No fee** is charged by a vault on devnet.

### 6.3 What it leaves out

Sealed shares, a management fee, a vault of vaults, and any real deposit. The specification
says pooling customers' money may be fund management, and that side is Ben's.

## 7. The screens

The board and the terminal stay. Added, following the front-end spec where these programs
back it:

- **Earnings Friday** shows every contract, by the Friday or the month's end it settles on,
  with the three buckets of a range side by side.
- **Options:** a chain by index and expiry, a payoff chart drawn from the settlement rule
  itself, and the house's quote for a side. Premiums are in test USDC.
- **Strategies:** the vaults, each with its rule in words, its value a share, what waits,
  and what it holds, and the combos of the demo as two entries in one transaction.
- **Portfolio:** one page of what an address holds across the perps, the contracts and the
  vaults, read from both services.
- **Start** (goals and sized plans) comes last and uses the others.

Still not built in this stage: sealed and revealed figures, a maker's desk, a wallet
adapter, and any sample figure.

## 8. The work, in order

| Package | What | Waits for |
| --- | --- | --- |
| 9 | Several contract cards at once: a binary or a range on any index, a window of weeks or a month, a card's status deciding what may be listed. The board shows them all | nothing |
| 10 | The reader of an account's transactions, an epoch's exact inflow, the past read back, and the cards of the measures of section 3.10 | question 1 |
| 11 | The protocol markets on those measures, perps and contracts, and an index of them in FUND-IDX's place | package 10 and the calibration |
| 12 | Options: the rule in the core with its proofs, the program, the price and its report, the services, the Options screen | question 4 |
| 13 | Vaults on perps: the program, a keeper's crank, the Strategies screen | question 5 |
| 14 | Vaults on options, the combos, Portfolio and Start | packages 12 and 13 |
| 15 | The deploy: the new services' units, the program's upgrade and the new program in the runbook | each package as it lands |

Package 9 is where the build starts. Its part in the reader, the price and the board needs
no decision. How a chain of contracts is listed on the program follows question 4.

## 9. Questions for Ben

Each is asked once. My proposal is in brackets.

1. **Exact figures at the point of collection.** The measures of section 3.10, each
   counted from every transaction of a named account, with the markets renamed to what is
   counted: Raydium's treasury USDC, JUP bought back, SOL collected by Pump.fun, and SOL
   collected by Axiom? fomo, BONK.fun and LAUNCH-SHARE are left out until an exact
   measure is found for them. [Yes.] **Answered on 29 November 2026: "Yes, build those".**
   Section 10 says what is built.
2. **History.** Each of those accounts' past transactions are read back as far as the RPC
   keeps them, and the calibration is made on that, as the first stage's was on Trillium's
   epochs. [Yes.]
3. **Solana's fees.** A range of three on the burn, beside the over and under that is
   live, in place of a market on total fees, which cannot be exact here. [Yes.]
4. **Options.** The slope of section 5: the split of a fully backed unit between two
   levels, a window's mean as what an option settles on, windows of up to 32 epochs, and the
   program upgraded in place on devnet. [Approve.]
5. **Vaults.** `program/vaults` as section 6 has it, and the four rules. [Approve the
   direction, and the program's interface comes back written out with what the check of the
   perps program found.]
6. **Keys.** A vault's crank needs a key that pays its fee. [The keeper's key that is on
   the host already, and no new key.]
7. **Anything of the first plan's questions 16 and 17** that changes with options and
   vaults: no licence, no real money and no real counterparty are built or implied, and the
   words on the site say so. [No change.]

## 10. Since the answers

Later on 29 November 2026 Ben said: "continue with building out the full vision of zKPI".
I take that as his word to build this plan through, to the proposals in brackets in
section 9, options and vaults among them. It is not his approval of a collar, a card or a
deploy: each of those still comes to him.

Built on 29 November 2026, after "Yes, build those", and not committed:

- **The reader of what a protocol collects** (`zkpi/collect.py`, `python -m zkpi collect --from
  N`). For each measure it lists every transaction of the account read, reads each one that
  did not fail, and keeps a line for each that counts: its signature, its slot and what it
  moved, to the last unit. It marks how far each account is read, through which slot and
  back to which, and an epoch has a figure only when every account is read across the whole
  of it. Where an account's list ends above the slot asked for, the epoch it ends in is not
  called read, since a list that ends may be the end of what the RPC keeps.
- **Four measures** in `configs/zkpi/cards.yaml`, under `collected`, and in
  `docs/zkpi_cards.md`: `pump_sol`, `axiom_sol`, `raydium_usdc` and `jupiter_jup`. They are
  settings of the reader. No card of a market is written on them yet, no live card's hash
  changes, and nothing lists.
- **Two read methods** more on the reader's list, `getSignaturesForAddress` and
  `getTransaction`. Neither sends, signs or simulates.
- **Tests:** `tests/test_zkpi_collect.py`, on transactions made as the RPC states them: what
  one transaction counts under each rule, a first read, a later read, a read back that stops
  and goes on, an epoch that is not wholly read, and a transaction the RPC no longer keeps.

- **The measures in the index** (`zkpi/observe.py`, `replay.py`): each wholly read epoch is
  an observation, and its input is the hash of every transaction it was counted from. A
  perp card may name a collected measure.
- **A gate** (`zkpi/fair.py`): a perp whose collar is not approved has its index published
  and is never in the price file, so nothing lists it, and it does not hold the others'
  epoch back.
- **Options, as the slope** of section 5 (`docs/zkpi_program.md`, Part C): the rule in the
  core with its Python copy held to the same cases, the program, and its tests on a local
  SVM. The fee uses the instance's own fee and not a fixed 15. A contract's kind is byte 11
  of its account and its number byte 12. A contract listed before keeps its address.
  The proof that the high side's part does not fall as the value rises is in two parts:
  Kani with a stand-in for the division, and Z3 for the division itself, since Kani did
  not finish on the real one in nine minutes. The services do not handle a slope yet, so
  none can be listed. On devnet the program's account would have to be extended before an
  upgrade, from 105,968 bytes to 111,264.

- **Several contracts at once, and a range of three** (`docs/zkpi_services.md`, section 8):
  a contract card on any index, three new cards (`JITO-TIPS-7E`, `SOL-APY-7E` and
  `SOL-BURN-RANGE-7E`), each one's price and backtest, the services and the board. A list
  in the settings says which cards may be listed and quoted, and it holds `SOL-BURN-7E`
  alone: the three new cards are proposed, shown as such, and nothing lists them. On
  history the over and unders score 0.04 to 0.07 against 0.25 for even odds. The range
  does not open near a third a side: the low side was paid in 49% of past windows, the
  middle in 15% and the high in 36%. A taker who knows the next observation takes 0.12
  to 0.19 of the payout a unit on every card (`docs/zkpi_binary.md`).
- **An option is capped,** which differs from section 5. A call to the index's cap would
  lock far more than the house's pool for any useful size, since the collars are wide. So
  a call is the high side of a slope from its strike to a level a few strikes above, and
  a put the low side from a level a few strikes below, and each is named so.

- **The vault program** (`docs/zkpi_vaults.md`): `program/vaults`, its rules in the core
  with ten proofs, and thirteen tests on a local SVM beside the perps program. The perps
  program is not changed: an address the vault program derives signs a trade through a
  call and pays its position's rent. Two rules are built, both on perps: the yield lock
  and an equal-weight basket. The two that need options are not. It differs from section
  6 in these ways: a set-up step names the platform and the perps program, so a stranger
  cannot make vaults; a settlement moves no token and `Pay` deals each holder; a
  settlement's time is the vault's period on the cluster's clock; and a `Collect` step
  gathers a payment the perps program made to another of the vault's token accounts.
  For Ben to weigh: a holder alone in a vault can take out a quarter of what is left each
  week and so never all of it, a `Pay` that cannot be made stalls the next settlement,
  and a vault's cap must fit the house's bound of 20 lots a market.

- **Option chains** (`docs/zkpi_services.md`, section 9, and `docs/zkpi_options.md`): two
  proposed cards, on Jito tips and on the staking return, each a chain of seven strikes of
  capped calls and floored puts for this Friday, the next and four weeks on. The house's
  price of a slope and its backtest, the listing and quoting in the services, the
  attestor's sweep made right for a slope, and an Options page with a payoff chart drawn
  from the settlement rule. Nothing lists a chain until its card is approved. Two legs
  are two transactions and not one, since two entries do not fit in one transaction, so
  the first can land alone, and the page says so. On history the price's error is 0.068
  for tips and 0.043 for the staking return, against 0.17 to 0.19 for a half every time.
  For the staking return since epoch 1064 it is 0.149 against 0.178, which is little
  better than a half.

- **The vault's services and pages** (`docs/zkpi_services.md`, section 10): `vaults-setup`,
  the crank `vaults-keeper`, a service of its own for the page (`vaults-api`, port 3199,
  under `/vaults/api/`), the Strategies and Portfolio pages, two units for the host, and
  Ben's steps in `docs/zkpi_devnet.md`, sections 18 to 21: the contract program's upgrade
  for options, the vault program's deploy, the deploy of the release, and approving a
  card. A deploy of this release starts neither new unit until the vault program's address
  is in the settings, which is not tried on a host. The page's service signs with the quote
  service's paying key, which is a new use of that key and Ben's to accept. The proposed
  caps are 10,000 test USDC for the yield lock, about ten lots, and 3,000 for the basket.
  The house's curve fills only about 1,638 of the basket's 3,000 inside the program's 1%
  band, almost none of it on tips: section 10.9 there has the choices.

Since the commit of 29 November 2026 (`3eeb884`), on 30 November:

- **The history was read back** as far as each account's transactions go or was asked:
  60 whole epochs of Raydium's treasury, 25 of Jupiter's buyback, 7 of Axiom's collector
  and 3 of Pump.fun's. Pump.fun's collector made its first transaction in epoch 1096,
  when Pump.fun changed its fee recipients, so its measure has no earlier history.
- **Raydium's and Jupiter's measures count only what the protocol's own two wallets
  signed,** so that nobody can move a figure by sending a gift to the account. Every
  payment I looked at was signed by one of them. Both histories are being read again
  under that rule.
- **Both are uneven.** Raydium's treasury was paid 245,000 USDC in epoch 1061 against a
  usual 5,000 to 15,000, in three payments by its own wallet. Jupiter's buyback took in
  3.2 million JUP in one epoch against a usual 200,000 to 350,000. The figures are exact,
  and what they follow is when each protocol chooses to pay, as well as what it earned.
- **The calibration measures such a measure on its own history** (`zkpi/calibrate.py`),
  from its first whole epoch, once it has nine in a row, and says which wait.

Checked on 29 November 2026, all of it together, on this machine: the five programs built
for Solana, 394 tests of the core, the programs and the services, the whole Python suite (829
passed, 1 skipped), 261 page tests, and `program/verify-core.sh` whole: 19 lemmas with Z3
and 46 harnesses with Kani, none failing. Not checked: anything of this stage on devnet or
on the host, the services' six tests on a local validator that were not rerun, and the
new units under systemd.

Not built: a Start page, the two vaults that need options, the protocol markets' cards and
collars and their markets, and the service on the host that reads what a protocol collects. A transaction's raw answer is not
kept, since anyone can ask the chain for it again by its signature.

## 11. The thirty protocols

On 30 November 2026 Ben said: "lets continue the zKPI work to get the top 30 solana protocols
generating revenue into the markets". Which thirty is taken from DefiLlama's public ranking
of Solana protocols by revenue over thirty days, read that day. The ranking is a pointer to
which protocols to look at and nothing more: no figure of a market comes from it, and each
protocol gets a market only where its revenue can be counted exactly from every transaction
of an account it collects into, as section 3.10 says.

In the ranking's order: Pump.fun, Jupiter, Axiom, Collector Crypt, fomo, Phantom, ORE,
DEX Screener, GMX on Solana, Meteora, GMGN, Raydium, BONK.fun, StonkFun, Solana itself,
Graphite Protocol, Orca, Pyth, Geodnet, Kamino, Binance Staked SOL, Jito, Nullmask,
Phygitals, Sanctum, Closer, Trojan, Marinade, Beezie and Render Network. Solana itself is
the burn, which is live. MetaMask, the next in the ranking, is looked at in its place.

| Protocol | Exact measure | State |
| --- | --- | --- |
| Pump.fun | SOL collected from its eight fee recipients | counted since epoch 1097, the collector's first whole epoch |
| Jupiter | JUP bought back | counted from epoch 1075 |
| Axiom | SOL its fee wallets send to their collector | counted from epoch 1090 |
| Raydium | USDC its own wallets pay to its treasury | counted from epoch 1040 |
| Solana | the burn | live |

### 11.1 What was found for the other twenty-six

Five searches on 30 November 2026 looked for each protocol's point of collection, starting
from its public fee adapter and its own documents, and read real transactions there on
Solana's public RPC. Every address and mint of a measure below was then checked on chain
again before it went into `configs/zkpi/cards.yaml`. The sizes are the searches' own, scaled
from a few dozen transactions each, and are not counted yet: the reader is counting the last
whole epoch of each.

| Protocol | Measure in the cards file | What it counts | Rough size an epoch |
| --- | --- | --- | --- |
| Collector Crypt | `collector_crypt_bank_usdc` | USDC its pack-sales wallet sweeps to the team's vault, 10,000 at a time | 207,000 USDC |
| Phantom | `phantom_sol`, `phantom_usdc` | what its swap fee wallet sweeps to its collector each hour | 490 SOL, 15,800 USDC |
| ORE | `ore_vaulted_sol`, `ore_buyback_sol` | SOL paid into its treasury at each round, and SOL spent on buyback | 1,400 SOL, 1,560 SOL |
| DEX Screener | `dexscreener_sol`, `dexscreener_usdc` | payments through its payment program into three wallets | 250 to 400 SOL, 15,000 to 25,000 USDC |
| GMX on Solana | `gmx_sol_usdc` | USDC a keeper claims into the treasury's account | 25,000 to 30,000 USDC |
| Meteora | `meteora_usdc`, `meteora_sol` | what one operator claims hourly into the treasury | 16,600 USDC, 300 to 400 SOL |
| BONK.fun | `bonkfun_sol` | what its own fee wallet claims from the launchpad | 7 SOL |
| BONKbot | `bonkbot_sol` | SOL arriving at its fee wallet. Users sign, so a gift would move it | 16 SOL |
| Orca | `orca_usdc` | what its fee-collection account pays out each hour, all protocol fees | 13,000 to 15,000 USDC |
| Binance Staked SOL | `bnsol_pool_fee` | the pool's fee in BNSOL | 134 to 137 BNSOL |
| Jito | `jito_pool_fee_jitosol` | the stake pool's fee in JitoSOL, not the DAO's other income | 44 to 45 JitoSOL |
| Nullmask | `nullmask_sol` | pool fees swept to its treasury. The sweep may be open to anyone to call | 37 SOL, uneven |
| Sanctum | `sanctum_infinity_fee_inf` | Infinity's fee, minted once an epoch in INF | 9 to 11.5 INF |
| Trojan | `trojan_sol` | what its fee wallets sweep to two collectors, twice a day | 90 to 100 SOL |
| Marinade | `marinade_bond_fee_sol`, `marinade_fee_withdrawn_sol` | its cut of validators' bond payments, counted two ways | 138 to 143 SOL |
| Beezie | `beezie_swap_usdc` | the 6% each buyback pays to a fee account | 4,000 to 10,000 USDC |

No exact measure in the reader's form:

| Protocol | Why |
| --- | --- |
| fomo | its fee account is too busy to read whole, and its multisig withdraws about weekly. Its fees of an epoch could be counted from the account's balance at the two ends of the epoch and those withdrawals, which the reader does not do yet |
| GMGN | its fee wallets hold fees for weeks before a sweep, so an epoch is mostly zero |
| Phygitals | everything lands in one busy wallet that also pays out, and the team's vault has been topping it up |
| Closer | the one sweep out of its vault carries more than earnings |
| StonkFun, Render | their revenue shows as tokens burned, which is in an instruction's data and not a change in a balance |
| Pyth | one payment a month, so an epoch is mostly zero |
| Geodnet | one wallet sends GEOD to be burned daily, and that the wallet is Geodnet's is not confirmed |
| Kamino | fees are swept two to twelve weeks apart, in over 250 tokens |
| Graphite | only one of nine recipient wallets can be tied to it |
| MetaMask | its fee wallets are never swept, see about 3,000 transactions a day, and take gifts |

Three things the searches found that matter beyond one protocol:

- **BONK.fun is far smaller than the ranking says.** The wallets the public adapter gives it
  are Raydium's launchpad's own, over every platform's fees. Two searches found this apart.
- **A stake pool's fee cannot be tied to the protocol's signer.** The update that mints it is
  open to anyone. Those measures are kept by which program ran, and a deposit into the pool
  adds to them at the depositor's own cost.
- **A measure filtered by a signer reads zero if the protocol changes that wallet.** A card
  on one has to say so, and the market has to stop when it happens.
