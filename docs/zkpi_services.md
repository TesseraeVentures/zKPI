# zKPI: what runs beside the programs

Package 5 of `docs/zkpi_plan.md`. Everything here is for a test on Solana devnet with test
tokens that are worth nothing. Ben makes every key and runs every deploy. Section 17 of
`docs/zkpi_devnet.md` says what is on devnet.

Two programs carry the zKPI markets. The three perps trade on a second instance of the perps
program with collateral, which is the same build at another address. The index on chain and
the contracts on it are `program/kpi`. This document says what runs beside each, what file
each service reads, and which key each holds.

A contract is an over and under, with one level and the sides NO and YES, or a range of
three, with two levels and the sides LOW, MID and HIGH. There are four contract cards. One is
approved and live, `SOL-BURN-7E`. Three are proposed: `JITO-TIPS-7E`, `SOL-APY-7E` and
`SOL-BURN-RANGE-7E`. Section 8 says what a proposed card is and how one is approved.

## 1. From a reading to a quote

Four steps in Python, each a command, each reading what the one before wrote. None holds a
key or sends a transaction.

| Command | Reads | Writes |
| --- | --- | --- |
| `python -m zkpi read` | Solana mainnet, by five read methods | `data/zkpi/readings` |
| `python -m zkpi index` | the readings and the kept history | `reports/zkpi/index.json` |
| `python -m zkpi fair` | the indices and the calibration | `reports/zkpi/fair_values.json`, the price file |
| `python -m zkpi onchain` | the indices, and when the last epoch ended | `reports/zkpi/onchain.json` |

The price file goes to the perps services. `onchain.json` goes to the three programs of
section 3. It holds, for each index, its number on the chain, its collar and its last 24
observations with the average the rule gives after each. For each contract card and each of
the next two Fridays it holds the contract's window, its level or its two levels, when its
entries stop, when it pays back, and the house's price for each side. An over and under is
in the list `binaries` and a range in the list `ranges`. Section 8.3 has the fields.

## 2. The perps: a second instance of the perps services

The publisher, the house's link, the keeper, the relayer and the ledger are the programs of
`docs/perps_services.md`, unchanged, pointed at the second instance's address and at the
zKPI price file. The maker is `maker run` on that file. Three things were added for them:

- **A market's cap.** A row of the price file carries `cap`. The publisher lists the market
  with it, and refuses a file that gives a listed market another.
- **The fee as a share of notional.** `"fee_of_notional": 0.0008` in the numbers file is
  eight hundredths of a percent of a lot's fair value in every market. The three indices
  move by very different shares of themselves, so a fee in moves could not give them one fee.
- **Margins of 20 and 5 moves** at the one tenor, `7E`, with the move the price file gives
  for margins.

`program/services/tests/zkpi_publish.rs` runs the publisher and the link on the real price
file of epoch 1098 on a local SVM. `maker/maker-cli/tests/cli.rs` runs the maker on it.

## 3. The index and the contracts: three programs

All three refuse any cluster but devnet or a local validator, by its genesis hash, as the
perps services do. The RPC's address is read from `WHETHER_RPC_URL` and never printed.

### 3.1 `kpi-setup`: the steps taken once, and the two listings

Each step is signed by whoever holds its key.

| Step | Signed by | What it does |
| --- | --- | --- |
| `initialize` | the upgrade authority | names the platform, the attestors and how many must agree, the challenge window in slots of the cluster, the fee and the mint |
| `list-indices --file F [--from-epoch N]` | the platform | lists each index of the file the chain does not hold, as of the file's last observation or of epoch N |
| `list-contracts --file F [--slot-ms N]` | the platform | lists each contract the file says may be listed now: an over and under with its level, a range with its two. Never a contract of a proposed card |
| `admit`, `fund-pool`, `set-quoter` | the platform, then the house | the house as a maker, its pool, the key its quotes are signed with |
| `pause`, `resume`, `set-attestors`, `withdraw-treasury`, `withdraw-pool` | the platform, or the maker | as named |
| `show` | no key | what the program holds |

Two things to know before the first listing:

- **An index begins where it is listed.** The chain's average starts from the file's average
  after the epoch it is listed from, and the attestor posts every later observation. A
  contract whose window began before that could never settle, so `list-contracts` does not
  list it. To have the current week's contract, list the indices from the epoch before its
  window.
- **The challenge window is in the cluster's own slots.** Two hours is 18,000 slots at 400
  milliseconds a slot. Measure the cluster's slot time on the day and say it with
  `--window` at `initialize` and with `--slot-ms` at `list-contracts`.

### 3.2 `kpi-attest`: the attestor, and the keeping anyone may do

`kpi-attest --file F [--every-secs N] [--once]`, with the attestor's key.

- For each index the chain holds, it posts the next observation after the last epoch the
  chain has stepped, and once that observation's window has passed it makes it final.
- Before it posts, it compares the chain's average after the last epoch with the file's. They
  are the same rule and agree to the last digit. Where they do not, it posts nothing more for
  that index and says so.
- It then sends what anyone may: it counts each contract's epochs as they become final, pays
  every stake of a settled contract, pays back every stake of a contract whose time has run
  out, and closes the record of a quote past its last slot.

It posts with its key and pays every fee from it. The key holds devnet SOL and nothing else.
Devnet runs one attestor, which is ours. The program takes two of three.

### 3.3 `kpi-rfq`: the house's quotes

`kpi-rfq --maker HOUSE --quoter FILE --file F --listen ADDR`, with a key of its own that
pays.

| Request | Answer |
| --- | --- |
| `GET /api/contracts` | each over and under and each range the chain holds, its kind, its levels, its state and what each of its sides is offered at, with the program's settings a page shows: how many attestors must agree, the challenge window in slots, the fee, and how long a quote waits |
| `GET /api/options` | each option the chain holds, which is a slope: a call or a put with its strike, its cap or floor, its state and what each of its two sides is offered at. Section 9.7 |
| `GET /api/stakes?taker=ADDRESS` | what a taker holds, each stake with its side's name and number |
| `POST /api/quote` with the taker, the contract, the side and the units | a quote the quoting key has signed, in a transaction that waits for the taker's signature. The side is `yes` or `no` for an over and under, `low`, `mid` or `high` for a range, or the side's number |
| `POST /api/enter` with the quote's id and the taker's signature | the transaction, sent |
| `POST /api/quote` with the taker and two `legs`, then `POST /api/enter` with the id and two `signatures` | two quotes prepared together, each in a transaction of its own, and sent in order. Section 9.7 |

- A quote names one taker and is taken once. The chain takes it for 150 slots, which the
  cards set, and the service keeps the prepared entry for 60 seconds. The service is told the
  cluster's slot (`--slot-ms`) and tells a page the lesser of the two in seconds, so the
  page's countdown ends when the chain would refuse. Devnet's slot was 240 milliseconds on 28
  November 2026, which makes a quote good for 36 seconds. The front-end spec of 28 November asks for 30 seconds: that is a setting
  of the cards (`binary.quote_slots`) and Ben's to change.
- The pages are answered from one look at the chain for `--hold-secs` (20 by default). A look
  asks for the newest transaction that names the program and for the slot, and reads the
  program's accounts again only if that transaction is a new one, or after ten minutes. So
  many open pages cost what one does, a quiet chain costs two small requests a look, and
  nothing is asked while no page is open. An entry that lands is followed by a new reading.
- The taker's own key signs the entry, in their browser. The service never holds it. The
  service's key pays the fee and the rent of the taker's two accounts, which come back to it
  when they are closed.
- The quoting key signs quotes and moves no money by itself: only the named taker's own
  transaction can take a quote.
- The house does not quote a contract whose levels are not the file's, a contract of a
  proposed card, a file older than two epochs, or a price made before the chain's index took
  its latest step. Each contract's price names the last epoch of its own index it was made
  from, since an epoch's tips are final later than its burn.
- With one maker, which is the house in this service, the request is not sent on to anyone,
  and the quote names the taker, as the program needs it to. The plan's line that a request
  travels without the taker's address is for more than one maker and is not built.

## 4. The contracts' prices

`docs/zkpi_binary.md` is written by `python -m zkpi binary --regime 1064` from each index's
history, with a section for each contract card, and `tests/test_zkpi_binary.py` holds it to
the code.

- **The rule.** For the epochs of the window not yet observed, it takes every past case of
  the same number of epochs the same distance ahead, as a multiple of the value of the epoch
  it is seen from, and applies each to the last epoch observed. The probability of a side is
  the share that land on it, with half a count added to every side, so a range's three
  probabilities sum to one. Each side is offered at its probability plus a half spread of
  0.06, and not below 0.03 or above 0.97.
- **How good it is.** On 1,295 prices of 185 windows each:

  | Card | Brier score | Even odds score | On the windows from epoch 1064, 203 prices |
  | --- | --- | --- | --- |
  | `SOL-BURN-7E` | 0.0686 | 0.25 | 0.1133 |
  | `JITO-TIPS-7E` | 0.0691 | 0.25 | 0.0629 |
  | `SOL-APY-7E` | 0.0397 | 0.25 | 0.1141 |
  | `SOL-BURN-RANGE-7E` | 0.216 | 0.6667 | 0.2899 |

  A range's score is summed over its three sides, so it is read against 0.6667 and not
  against 0.25. The range's MID was paid in 15% of its prices' windows: the burn has kept
  moving, and the middle of the trailing sums is where it lands least.
- **What it cannot do.** It prices from whole epochs. A taker who knows the next epoch's
  observation takes between 0.12 and 0.19 of the payout on each unit they choose, on
  every card at every half spread tried. The epoch in progress can be read from Solana by
  anyone, so a taker's real advantage is somewhere between nothing and that. The rule does
  not read the epoch in progress. This is the contracts' main weakness as built.
- **The schedule.** A contract's last epoch is the latest one whose observation is expected
  to be final before a Friday at 16:00 UTC. Entries stop when that epoch begins. A contract
  is listed only when every epoch before its window is observed and entries would stay open
  a day, so each Friday's contract is listed about a week before it settles. How long an
  observation takes to be final is set by card: 6 hours for the burn, and 20 for the tips
  and for the staking return, which needs them. Both are settings.

## 5. Keys

All are devnet keys that hold devnet SOL and test tokens only. Ben makes each one.

| Key | Where | What it signs |
| --- | --- | --- |
| The upgrade authority of `program/kpi` | Ben's machine | the deploy and `initialize` |
| The platform's | the host, as for the perps | the two listings, admission, a pause |
| The attestor's | the host | observations, and the fees of the keeping |
| The house's | Ben's machine | funding its pool and naming its quoting key |
| The house's quoting key | the host | quotes. It moves no money by itself |
| The quote service's own | the host, which Ben allowed on 28 November 2026 ("Yes, add it") | the fee and rent of each entry |

## 6. Tests

- `program/services/tests/kpi.rs`, on a local SVM: the file read whole, the chain's average
  equal to the Python one on the real observations of all three indices, a contract listed,
  quoted, entered, settled and paid, one that pays back, and an attestor stopped by an average
  that is not the file's. A range of three from its listing to its claim, one that pays
  back, a file written before a range existed, and a proposed card's contract that is
  neither listed nor quoted.
- `program/services/tests/kpi_localnet.rs`, on a local validator (`program/run-localnet.sh`):
  the three programs as they are run, over RPC, through a week's contract from its listing to
  its payment. Solana's own Ed25519 program checks the quote.
- `tests/test_zkpi_binary.py` and `tests/test_zkpi_chain.py`: the price, the window, the
  backtest and the file.

- `program/services/tests/kpi_localnet.rs` has a second test, of the whole instance: the perps
  program with collateral and `program/kpi` on one validator with one mint, the three perps
  listed with their collars from the price file of epoch 1098 and quoted, the indices posted
  by `kpi-attest` as a host runs it, the week's contract listed, and the perps relayer and
  `kpi-rfq` up. A visitor with a key and nothing else is given test tokens by the relayer's
  faucet and enters the contract with them. It takes under a minute.

Of the three programs, `kpi-setup initialize` has run on devnet (section 17 of
`docs/zkpi_devnet.md`). The attestor and the quote service have not.

## 7. The screen

`site/zkpi` is the page, in plain files with no packages, tested under Node with the rest of
`site/test`.

| File | What it is |
| --- | --- |
| `site/zkpi/index.html`, `app.js`, `zkpi.css` | the board: the three indices, every contract grouped by when it settles, and how each number is calculated |
| `site/zkpi/model.js` | everything the board works out, apart from the screen: figures, the question a contract asks, the plain summary of a quote, and the check of an entry before the key signs |
| `site/zkpi/perps/index.html` | the perp terminal of `site/perps` in the words of this test. It has the same elements under the same ids, so the terminal's own scripts and styles serve it |
| `deploy/zkpi/site.sh DEST` | puts the site together as a host serves it: `/` the board, `/perps/` the terminal, `/assets/` |

What the board shows comes from three places. `python -m zkpi publish --public DIR` writes
`DIR/zkpi.json`, the indices, their history, their collars and the cards, and
`DIR/markets.json`, the list the terminal names its markets from, with each card as the rows
of "About this market". `kpi-rfq` gives the contracts as the chain holds them. The perps
relayer gives each perp's mark and the visitor's test tokens. Where one does not answer, the
page says so and shows no figure in its place. The terminal is given no price file, so it
draws the chain's prices and nothing of a model.

A visitor's key is the one the terminal makes: the browser's own, which cannot be read out,
and one key for both pages since they are one origin. The quote service prepares an entry
and the page reads it before the key signs (`checkEntry`): only the service and the visitor
sign, the service pays, there are two instructions and no other, Solana's own check of the
house's signature on a quote and the program's `Enter`, the quote is for this program, this
maker, this visitor, this contract, this side and the price shown, and `Enter` takes exactly
that quote for exactly the units asked. A message changed by one bit in any of those is not
signed, which `site/test/zkpi-model.test.mjs` holds it to on a real quote
(`site/test/fixtures/zkpi-entry.json`, written by `program/services/tests/kpi.rs`).

The board follows Ben's front-end spec of 28 November 2026 and the Whether zKPI design
system where the first stage's programs can back them: the lockup with the eclipse, the one
iridescent hairline, the tokens of the Void theme, the small mono label, the question card
with YES and NO prices and "You pay", "You receive if right" and "Profit if right", the
quote's life (requested, quoted with a countdown and the plain summary and the most that can
be lost, then confirmed, declined or run out), what others see stated where a visitor
confirms, the methodology rows from the card's own data, the settlement's stages from the
program's own settings, the glossary in one place, and the countdown to the contract's last
observation in the notice bar. `docs/zkpi_plan.md`, section 11, lists what of that spec the
first stage does not build and why.

`program/run-zkpi-demo.sh` puts the whole site up on this machine at
`http://127.0.0.1:3198/`: the second localnet test left running, with a front
(`program/demo-front-zkpi.py`) that serves the pages under the host's own headers file and
routes `/api/` and `/perps/api/` as the host's nginx does. On 28 November 2026 the board and
the terminal were tried in a browser on it: test tokens from the faucet, a perp bought on the
staking return, and ten units of YES quoted, checked, signed by the browser's key and
entered. A `style` attribute the content security policy refuses was found that way and
removed.

## 8. Several contracts at once

Package 9 of `docs/zkpi_stage2.md`. Until it, one contract card existed and the code assumed
it. Nothing of it has run on the host or on devnet.

### 8.1 The cards

A contract card may be on any measure a perp card has, and has one level or two (`levels: 2`
on the card). Three cards are added. `SOL-BURN-7E` is as it was, so its hash is unchanged.

| Card | What | Sums |
| --- | --- | --- |
| `SOL-BURN-7E` | over and under, approved and live | `SOL-REV-PERP` over seven epochs |
| `JITO-TIPS-7E` | over and under, proposed | `JITO-MEV-PERP` over seven epochs |
| `SOL-APY-7E` | over and under, proposed | `SOL-APY-PERP` over seven epochs |
| `SOL-BURN-RANGE-7E` | range of three, proposed | `SOL-REV-PERP` over the seven epochs of `SOL-BURN-7E` |

- **The staking return's level is a sum.** The contract program adds a window's
  observations, so the value and the level of `SOL-APY-7E` are a sum of seven percentages. A
  value of 42 is a mean of 6 percent a year. The card says so, and the board writes the mean
  beside the level.
- **A range's two levels** are set when it is listed, from the 22 sums of seven epochs in a
  row over the 28 epochs before the window, in rising order. The lower level is the mean of
  the 7th and the 8th, and the upper the mean of the 15th and the 16th, each rounded down to
  six decimals. If the two come out equal, no contract is listed. The rule is in Python
  once (`zkpi.index.range_levels`). The levels reach the program as numbers in
  `ListContract`, so there is no copy of it in Rust.
- **A range's sides** are numbered as the program numbers them, by how many levels the sum
  reaches: 0 is LOW, 1 is MID and 2 is HIGH.

### 8.2 The gate

`binary.listed` in `configs/zkpi/cards.yaml` names the contract cards that may be listed and
quoted on chain. It names `SOL-BURN-7E` alone. A card that is not named is proposed.

| Layer | What a proposed card gets | What it does not |
| --- | --- | --- |
| `python -m zkpi binary` | a section of `docs/zkpi_binary.md` with every measure the others have | |
| `python -m zkpi onchain` | its contracts with their levels and probabilities, marked `approved: false` | `listable` is false and every ask is empty |
| `kpi-setup list-contracts` | | no listing, whatever else the file says of the contract |
| `kpi-rfq` | a row in `/api/contracts` if the chain holds such a contract all the same | no ask, and `no_offer` to a request for a quote |
| the board | its question, its sides in words, "proposed, not listed" and its measured score | no price and no button |

Ben approves a card by adding its id to the list. Nothing else changes with it.

### 8.3 The file's fields

The fields an over and under entry had keep their names and meanings: `card`, `index`,
`first_epoch`, `last_epoch`, `epochs`, `level`, `settles_on`, `closes_at`, `times_out_at`,
`listable`, `probability_yes`, `samples`, `observed` and `asks` with `yes` and `no`. The
services that are live read `binaries` alone, so a range is never among what they read.

| Field | On | What |
| --- | --- | --- |
| `ranges` | the file | the list of ranges, each with the fields below and none of `level`, `probability_yes` or `asks` |
| `kind` | every contract | `over_under` or `range` |
| `approved` | every contract | whether its card is named in `binary.listed` |
| `as_of` | every contract | the last epoch of its own index the price was made from |
| `levels` | every contract | its one or two levels, or nothing while they cannot be set |
| `probabilities` | every contract | each side's probability by its number, summing to 1,000,000 |
| `side_asks` | every contract | each side's ask by its number, or nothing for no offer |

The file's own `epoch` is now the newest epoch any index has observed. Each index is priced
from its own last epoch and that epoch's timing.

`/api/contracts` adds to each row `kind`, `levels`, `sides` (each with `side`, `name` and
`ask`) and `outcome_side`. `level` and `asks` stay, and a range's `asks` are both empty.
`/api/quote` adds `side_number` to its answer, and `/api/stakes` adds `kind` and
`side_number` to each stake.

### 8.4 What differs from what was asked, and what was decided here

- **A range is in a list of its own, `ranges`,** and not among `binaries`. The services that
  are live find a contract by its index and last epoch with one level. A range on the burn
  beside the over and under of the same epochs would have been found in its place.
- **The board shows no price for a proposed card.** It shows the card's question, levels and
  measured score. The file has the probabilities, and no page is given them.
- **The measured score on the board is worked out by `python -m zkpi publish`** from the
  published observations, with the function the report uses. The host's job does not run
  `python -m zkpi binary`, so reading that command's file would have left the board without
  the figure.
- **The tips and the staking return are given 20 hours to be final,** from the card's own
  reading rule. It is a setting and is not measured: the reader has kept the tips of one
  epoch so far.
- **A range's Brier score is summed over its three sides.** It is not comparable with an
  over and under's, and the report and the board say what even odds score beside each.
- **`program/kpi` is being given a second kind of contract, a slope,** by package 12. The
  services here name a contract with two levels a range. They will need the contract's kind
  from the program before a slope is listed.
- **Not done:** `tests/kpi_localnet.rs` has no range. It lists and quotes the one approved
  card as before.

## 9. Options: chains of capped calls and floored puts

The options of `docs/zkpi_stage2.md`, sections 5 and 7, from the cards to a screen, on the
slope of `docs/zkpi_program.md`, part C. Nothing of it has run on the host or on devnet, and
the program on devnet is the build of part B, which has no slope. No card of options is
approved, so every chain is proposed: priced, measured and shown, and neither listed nor
quoted. Section 9.11 says where this differs from the plan and what was decided here.

### 9.1 What an option is here

- **A call struck at K** is the high side of the slope from K up to its cap. **A put struck
  at K** is the low side of the slope from its floor up to K. Each unit holds exactly 1.00
  test USDC, and is split between the two sides at settlement by the program's rule.
- **The cap and the floor are four strike steps from the strike** (`cap_steps` on the card),
  and not the index's collar, which is what the plan had. The collars are wide. A unit backed
  in full over a whole collar would be worth a few hundredths of itself at the money, and a
  useful size would lock more than the house's pool. The page and the cards name each option
  plainly: "call, capped at X" and "put, floored at X".
- **The other side of each is the writer's.** A taker may take it, and then locks most of the
  unit and receives what the option does not pay its buyer.
- **A level is a sum, and is written as a mean.** The program adds a window's seven
  observations, so a strike, a cap and a floor are sums. Every one of them is a mean times
  seven, by the strike rule, so the page writes each as a mean an epoch with nothing rounded.

### 9.2 The cards, and the strike rule

Two cards of a new kind, `options`: `JITO-TIPS-OPT-7E` on the measure of `JITO-MEV-PERP` and
`SOL-APY-OPT-7E` on that of `SOL-APY-PERP`. No card that was there is changed, and
`tests/test_zkpi_option.py` holds each of the seven to its hash.

A chain is a card's options for one Friday: seven strikes, a call and a put at each. A card
names three expiries, each with the number of epochs before a chain's last epoch at which its
strikes are set:

| Expiry | Its window | Strike epoch |
| --- | --- | --- |
| this Friday | the seven epochs a contract card of that measure names for that Friday | 7 epochs before the last |
| next Friday | the same, a week on | 14 before the last |
| the Friday four weeks on | the same, four weeks on | 35 before the last |

The windows are made by the contracts' own schedule (`zkpi.binary.windows`, now told which
Fridays). The strike rule, in whole numbers of millionths (`zkpi.option.strikes_of`):

1. Take the 28 epochs that end at the strike epoch and form the 22 sums of seven in a row,
   oldest first. With a strike epoch 7 before the last, these are the sums the over and
   under of that window takes its level from.
2. The money is the newest sum, the seven epochs that end at the strike epoch.
3. The move is the 8th smallest of the 15 differences, without sign, between each sum and the
   sum seven epochs after it.
4. The step, as a mean an epoch, is the move divided by seven, rounded down to a millionth
   and then to its two leading digits. If it is nothing, no chain is made.
5. The middle strike, as a mean, is the multiple of the step nearest to the money divided by
   seven, the upper one if two are as near. The strikes are that and three steps either side.
6. A call's cap is four steps above its strike and a put's floor four below. A put whose
   floor would be below nothing is not made.

The rule was chosen on the history of epochs 880 to 1098. The newest sum is a better middle
than the median of the 22: with the median, the staking return's window summed to between
the lowest and the highest strike in 67% of this Friday's chains, and with the newest sum in
89%. With a step of one move, and not half a move, the tips' sum is among the strikes in 86%
of this Friday's chains and 82% of those four weeks on. The staking return has fallen all
year, and four weeks on its sum is among the strikes in 39%.

**A chain's strikes are a rule on its last epoch and its expiry alone,** so the file names
the same chain whenever it is made, with no state kept, and a chain on the chain is the
file's. The cost is that one Friday has three chains over its life: the far one, listed four
to five weeks ahead, the one listed as next Friday's, and the near one. They are three sets
of contracts on the same seven epochs. A chain is quoted while it is one of the three the
file names, which is about a week, and an entry into it is held until it settles.

### 9.3 A contract's number

`ListContractAs` takes a number from 0 to 255. An option's number is

    (expiry's place on the card * 7 + strike's place, lowest first) * 2 + (0 for a call, 1 for a put)

So this Friday's chain has 0 to 13, next Friday's 14 to 27 and the far one 28 to 41, and every
contract of an index and a last epoch has its own address. **An even number is a call and an
odd one a put.** The services read which option a slope is from the number in its account
(`OptionKind::of`), and refuse a file that says otherwise.

### 9.4 The price, and how good it is

`zkpi/option.py`. The past cases are the ones the contracts' price is made from: for every
past epoch, the sum of the same number of epochs the same distance ahead, as a multiple of
that epoch's own value, applied to the last epoch observed. Each gives a value for the
window, rounded down to a millionth, and so a share of the unit for the high side. The
expected share is their mean with one case of a half added. The low side's is the rest. Each
side is offered at its expected share plus the half spread of the `option` settings, 0.06,
and not below 0.03 or above 0.97.

`python -m zkpi option --regime 1064` writes `docs/zkpi_options.md`, and
`tests/test_zkpi_option.py` holds it to the code. Each chain is priced on the eve of each of
the seven epochs after its strike epoch. The error is the mean squared distance between the
expected share of the high side and the share it was paid.

| Card | Chains | Prices | Error | A half every time | Expected less paid |
| --- | --- | --- | --- | --- | --- |
| `JITO-TIPS-OPT-7E` | 505 | 42,925 | 0.0678 | 0.1737 | 0.0676 |
| `SOL-APY-OPT-7E` | 505 | 48,734 | 0.0429 | 0.1889 | -0.014 |

By expiry the error is 0.0286, 0.0812 and 0.1034 for the tips and 0.0135, 0.0476 and 0.0768
for the staking return. On the tips the rule expects more for the high side than came. On
the staking return's chains from epoch 1064 the error is 0.1491, where a half has 0.1783.

A taker who knows the next epoch's observation takes between 0.012 and 0.075 of the unit on
each unit they choose, at every half spread tried. The rule prices from whole epochs, and the
epoch in progress can be read from Solana by anyone. This is the options' main weakness as
built, as it is the contracts'.

### 9.5 The gate

A card of options is approved as a contract card is: by its id in `binary.listed`. None is.

| Layer | What a proposed card gets | What it does not |
| --- | --- | --- |
| `python -m zkpi option` | a section of `docs/zkpi_options.md` | |
| `python -m zkpi onchain` | its chains and contracts with their levels and expected shares, marked `approved: false` | `listable` is false and every ask is empty |
| `kpi-setup list-contracts` | | no listing, whatever else the file says of it |
| `kpi-rfq` | a row in `/api/options` if the chain holds such a slope all the same | no ask, and `no_offer` to a request for a quote, alone or as a leg |
| the options page | its strikes, what each option is, "proposed, not listed" and its measured figures | no price and no button |

### 9.6 The file's fields

`onchain.json` has two lists more. `binaries`, `ranges` and every field they had are as they
were, and a service built before an option reads neither new list.

`options`, one entry a contract:

| Field | What |
| --- | --- |
| `card`, `index`, `first_epoch`, `last_epoch`, `epochs`, `as_of`, `settles_on`, `closes_at`, `times_out_at`, `approved`, `listable`, `samples`, `observed` | as on a contract by levels |
| `kind` | `slope` |
| `option`, `side` | `call` with side 1, or `put` with side 0: the side of the slope that is the option |
| `number`, `position`, `weeks` | its number on the chain, its strike's place in the chain, and its expiry |
| `strike`, `levels` | the strike, and the slope's low and high level, as sums in millionths |
| `strike_epoch`, `step` | the epoch its strikes were set at, and the strike step as a sum |
| `probabilities` | the expected share of the low side and of the high side, summing to 1,000,000 |
| `side_asks` | the low side's ask and the high side's, or nothing for no offer |

`option_chains`, one entry a chain: the fields of the first row above, then `weeks`,
`strike_epoch`, `step`, `money` and `move` (the rule's two figures, as sums), `strikes`
(nothing while the strike epoch is not observed) and `numbers`, its contracts' numbers.

`python -m zkpi publish` writes a third file, `options.json`, for the options page: each card
with its status, its terms, its measured figures and its chains with their strikes and each
contract's number and levels. No price and no expected share is in it.

### 9.7 The services

- **What a contract is, is read from its account.** `kind_of` and `side_of` take the
  contract's own kind. A slope has two levels, as a range has, and is never called one.
- **`kpi-setup list-contracts`** lists an option with `ListContractAs`, kind slope, with its
  number and its two levels. An over and under and a range are listed as they were.
  `kpi-setup show` says which option a slope is.
- **`GET /api/options`** is the slopes the chain holds, with what `/api/contracts` tells a
  page beside its rows. A row has `contract`, `card`, `kind`, `option`, `option_side`,
  `number`, `index`, `first_epoch`, `last_epoch`, `epochs`, `strike`, `levels`, `sides`
  (each with `side`, `name`, which is `low` or `high`, `takes`, which is `buy` or `write`,
  and `ask`), `settles_on`, `closes_at`, `state`, `counted`, `sum`, `high_share` (the share
  of a unit the high side is paid, once settled), `open_units`, `index_epoch` and
  `index_value`. `/api/contracts` is the contracts by levels alone, as before.
- **`POST /api/quote`** takes a side of a slope by `low` or `high` or by its number. Its
  answer adds `kind`, `option`, `strike` and `takes` for a slope. The fee is the program's
  fee for the contract's kind, which for a slope is the lower of the fee on the unit and a
  tenth of what the taker pays.
- **Two legs.** `{taker, legs: [{contract, side, units}, {contract, side, units}]}` is
  answered with `id`, `pays`, `fee`, `last_slot`, `slot` and `legs`, each leg with its own
  `message` and the figures of a quote. `POST /api/enter` then takes `{id, signatures}`, one
  signature a leg. Each is checked before anything is sent, and the entries are sent in
  order. The answer has `entered`, each with its signature and slot, and `refused`, which is
  nothing or the leg the chain refused and why. If the first is refused, nothing is entered.
  Before two legs are prepared the service checks that the house's pool can back both and
  that the taker holds enough for both.
- **`GET /api/stakes`** gives a stake on a slope `kind`, `option`, `strike`, `levels`,
  `side`, `side_number`, `takes`, `units`, `paid`, `state` (`open`, `settled` or `pays
  back`) and `receives`, the taker's part once it has settled. A stake on a contract by
  levels is as it was.
- **The attestor's sweep** counts a slope as any contract. It works out the taker's part of
  a stake by the program's own rule on a copy of the contract (`taker_part`), and no longer
  takes a contract's outcome for the side that won. One `Claim` pays the taker their part and
  the maker's pool the rest. A slope that runs out of time is paid back as any contract is.

### 9.8 Why two legs are two transactions

The plan has a straddle as two entries in one transaction. That does not fit. `Enter` takes
its quote only with Solana's check of the house's signature right before it, and that check
carries the whole quote. One entry is a transaction of 1,022 bytes. Two entries in one would
be 1,462, and a transaction may be 1,232 (`tests/kpi.rs` measures both). So two legs are two
transactions, prepared together under one blockhash, each read by the page, signed together
and sent one after the other. The first can land where the second does not. The page and the
quote's own sheet say so.

### 9.9 The screen

| File | What it is |
| --- | --- |
| `site/zkpi/options/index.html`, `app.js`, `options.css` | the page: an index and an expiry, the chain, a ticket of one or two legs with a chart of what they pay, the quote's sheet, what the address holds, and each card's words |
| `site/zkpi/options/model.js` | everything the page works out: the settlement rule and the fee, a chain's rows, a ticket's figures and chart, the check of each leg before the key signs, and the summary of a quote |

- **The chart is drawn from the settlement rule.** `slopeSplit` is the program's `slope` in
  the browser, held to the 82 cases the program's copy is held to
  (`tests/fixtures/zkpi/slope_cases.json`), and `slopeEntry` is its fee, held to the 51. What
  the legs pay at each level, the most and the least they can pay, and what is locked are all
  made with them.
- **Each leg is read before the key signs,** as the board reads an entry (`checkEntry`, now
  told a slope's side by its number). The service's figures are then held to the transaction
  and to the program's fee.
- **A proposed chain** shows its strikes and "call, capped at X" and "put, floored at X" for
  each, "proposed, not listed" and the measured figures. It has no price column and no button.
- The board has a link to it. `deploy/zkpi/site.sh` puts it at `/options/`, the nginx site has
  `= /options` and `= /options/` as it has for the perps, and the host's check asks for the
  page, its three files, `/data/options.json` and `/api/options`.
- `options.json` is written by the reader's job, which runs every three hours. After a
  deploy that first carries this page, the page says the options could not be read, and the
  host's check fails on that file, until the job has run once
  (`systemctl start whether-zkpi-read.service`).

`ZKPI_DEMO_OPTIONS=1 program/run-zkpi-demo.sh` lists and quotes the chains on this machine,
as an approval of the two cards would. On 29 November 2026 the page was tried in a browser
that way, on a local validator with the three programs as a host runs them: 84 options
listed by `kpi-setup`, a call and a put picked, the chart of the straddle drawn, a quote
that ran out after its 15 seconds, both legs then quoted, read, signed by the browser's key
and entered as two transactions, and a put written. Without the switch the page shows each
chain as proposed.

### 9.10 Tests

- `tests/test_zkpi_option.py`: the cards and their hashes, the strike rule by hand, the
  numbering, the price, the backtest and its report, the file for the services, the gate and
  the page's file.
- `program/services/tests/kpi.rs`, on a local SVM: the file's options read and a broken one
  refused, a chain listed as slopes and served as calls and puts, a call and a put entered,
  counted, settled and claimed with the sum below, inside and above their levels, a stake's
  part by the program's rule, two legs with every refusal and a second leg the chain refuses,
  an option that pays back, and the gate.
- `site/test/zkpi-options.test.mjs`: the model and the page as files, on quotes the service
  gave (`site/test/fixtures/zkpi-option-entry.json`).

### 9.11 What differs from the plan and the brief, and what was decided here

- **The cap is four steps, not the collar** (9.1), which was decided before this was built.
- **Two legs are two transactions** (9.8). The plan and the brief had one.
- **A Friday has three chains over its life** (9.2). The brief had strikes "set when a chain
  is listed". A file made with no state cannot know when that was, so the strike epoch is a
  rule on the chain's last epoch, and the far chain and the near chain of one Friday are
  different contracts.
- **The middle strike is the newest of the trailing sums, and not their median,** from the
  measurement in 9.2.
- **A chain pays back ten epochs after its window,** where a contract pays back after four
  (`option.timeout_epochs`). A chain is listed up to five weeks ahead, and `list-contracts`
  turns its moments into slots at the slot time of that day. If the cluster's slots then run
  faster than that by more than about a fifth, a far chain reaches its time-out before it
  settles and pays back.
- **The options have a request of their own, `/api/options`,** and are not among
  `/api/contracts`, so the board that is live is told nothing new.
- **The options page's data is a file of its own, `options.json`.** `zkpi.json` is as it was.
- **A card of options is approved in `binary.listed`,** the list the contract cards have.
- **The price's settings are a section of their own, `option`,** with the contracts' half
  spread and least price to start with. How many units a quote names and how long it is good
  for are the contracts' settings.
- **The house quotes only the chains the file names.** A chain that was the far one and is
  not yet next Friday's is on the chain and is not quoted for two weeks. Its stakes settle as
  any do.
- **The terminal's page has no link to the options page.** It is held to the weather
  terminal's own elements by a test. The board links to it.
- **Not done:** `tests/kpi_localnet.rs` has no option in its own run. It lists and quotes
  them only under `ZKPI_DEMO_OPTIONS`. Points 6 and 7 of `docs/zkpi_program.md`, C.9, are
  what this package does.

## 10. The vaults: a set-up tool, a crank, a service for visitors and two pages

Package 13 of `docs/zkpi_stage2.md`, with the Portfolio of package 14, beside the program of
`docs/zkpi_vaults.md`. Nothing of it has run on the host or on devnet, the vault program is
deployed nowhere, and no key was made. Ben's steps are sections 18 to 21 of
`docs/zkpi_devnet.md`. Section 10.9 says where this differs from sections 6 and 7 of the plan
and what was decided here. The vault program is not changed.

### 10.1 `vaults-setup`: the steps taken once

| Step | Signed by | What it does |
| --- | --- | --- |
| `initialize --platform A --perps A` | the program's upgrade authority | names the platform, which makes vaults, and the one perps program every vault trades on |
| `create --number N --rule yield-lock\|basket --markets M:T[,M:T] --cap U --min-deposit U --maker A [--period-secs N] [--max-age-slots N] [--registry FILE]` | the platform | makes a vault. A market is named as the platform's registry names it, or by its number and days |
| `show` | no key | each vault: its rule and numbers, what waits, and what it holds at the index |

Before `create` sends anything it reads each market's index and point value from the chain,
says what the cap buys there at 1x, and refuses a cap whose position would be past what the
maker takes in that market, which is the house's 20 lots on devnet. Like the other tools it
refuses any cluster but devnet or a local validator.

### 10.2 The two vaults of the first slate, and their caps

The numbers are the runbook's (section 19.5 there), worked out on the price file of epoch
1098 and held to it by `tests/test_deploy_zkpi.py`.

| Vault | Rule | Cap | What the cap buys at the index |
| --- | --- | --- | --- |
| 1 | the Validator Yield Lock: short SOL-APY-PERP at 1x | 10,000 test USDC | a lot is worth 1,000.01, so 9.999 lots: half of the house's 20 |
| 2 | an equal-weight basket, long SOL-REV-PERP, JITO-MEV-PERP and SOL-APY-PERP | 3,000 test USDC | 1,000 in each: 2.579, 3.848 and 0.999 lots |

- The second vault stands in for the Solana Fundamentals Index: FUND-IDX-PERP does not
  exist, so it is the three perps that do.
- At the floor of its collar the yield lock at its cap would be short 14.609 lots.
- **The house's curve fills only part of the basket.** A vault's trade may be no more than a
  hundredth from the index, which is the program's rule. The house's half spread is a
  quarter of a daily move: 0.03% of the staking return's index, 0.64% of the burn's and
  0.96% of the tips'. Its price then moves with what it holds. Measured with the fill rule
  on the cards' quoting settings and nothing else on the house's book
  (`services/tests/vaults.rs`): the yield lock's 9.999 lots fill whole, eight in one slot
  and the rest in the next. Of the basket, the staking return's part fills whole, 1.564 of
  the burn's 2.579 lots and 0.128 of the tips' 3.848. So about 1,638 of the 3,000 is in
  positions and the rest stays in the vault's cash. Section 10.9, point 9, is what Ben can
  change.

### 10.3 `vaults-keeper`: the crank

`vaults-keeper [--every-secs N] [--quiet-secs N] [--window-secs N] [--once]`, with a key
that pays fees. Every instruction it sends is one anyone may send. For each vault, in this
order:

1. **Pay.** Each holding the last settlement dealt is paid. Where the vault's cash is short
   of what the settlement set aside, the margin gives it up first, by a rebalance with no
   lots. An owner with no token account to be paid into is given the usual one, at the
   keeper's cost, so that no later settlement waits on them.
2. **Settle.** Once the vault's settlement epoch has begun on the cluster's clock and every
   holding of the one before is paid. A vault with no shares and no request is left alone.
   If a market's terms are older than the vault takes, it sends nothing and says so.
3. **Collect.** What any other token account of the vault's authority holds, and what its
   waiting account holds beyond the deposits that wait.
4. **Trade, and then the margin.** At a moment chosen at random within `--window-secs` (two
   hours) after a settlement, and for the yield lock after its index is published again. It
   takes the markets that are to be sold down first. In each it asks the fill rule, the
   perps program's own, for the most lots the maker's curve fills at an average inside the
   limit, and sends that step. It goes on until the vault is at its target or nothing more
   fills, and then brings each margin to 1x. A gap under a hundredth of a lot is left.

- **What it asks of the RPC.** A pass first asks which transaction last named the vault
  program, and ends there while that is the one it last read under and no moment it waits
  for has come. A reading is two requests, and one more for each vault: everything the vault
  program owns, every account of the perps program and the token program its vaults name,
  with the cluster's clock, and the token accounts each vault's authority holds. It reads
  again after each step it sends. An index moves with no transaction that names the vault
  program, so the chain is read once an hour whatever it says. Once an hour it says in its
  journal what it asked. `services/tests/vaults.rs` holds both counts.
- **What is refused is tried again after five minutes,** and a trade the curve fills nothing
  of after an hour. Each is said once when it happens.
- **The random moment** is from the operating system's randomness. It is not kept: a keeper
  that starts again picks a new one.

### 10.4 `vaults-api`: what a visitor's browser talks to

A service of its own, at `/vaults/api/` on a host. Section 10.9, point 1, says why it is not
a part of the relayer or of the quote service.

| Request | Answer |
| --- | --- |
| `GET /vaults/api/vaults` | `network`, `test_tokens`, `program`, `relayer` (the key that pays), `perps`, `slot`, `time` (the cluster's clock), `prepared_secs`, and `vaults` |
| `GET /vaults/api/holdings?owner=A` | `owner`, `slot` and `holdings`: what the address holds in each vault |
| `GET /vaults/api/holders?vault=N` | `vault`, `number`, `holdings` (how many) and `holders`: every holding, the largest first, 200 at most |
| `POST /vaults/api/prepare` | `{owner, vault, kind: "deposit", amount}`, `{owner, vault, kind: "cancel"}` or `{owner, vault, kind: "withdraw", shares}`: `id`, `message`, `expires_in`, `kind`, `vault`, `number`, and `amount` with `rent`, or `shares` |
| `POST /vaults/api/submit` | `{id, signature}`: `signature` and `slot`, once the chain has answered |
| `GET /vaults/api/health` | `ok` and `network` |

- **A vault's row:** `vault`, `number`, `rule` (`yield-lock` or `basket`), `maker`, `cap`,
  `period`, `min_deposit`, `max_age_slots`, `shares`, `value_per_share` (at the last
  settlement, in millionths of a raw unit a share), `settlements`, `next_settlement` (when
  it may next settle, on the cluster's clock), `due`, `waiting_in`, `asked_out`, `owed_out`,
  `requests`, `unsettled`, `cash`, `value` (now, at each market's index), `holders`, `last`
  (the last settlement's numbers, or nothing before a first) and `markets`.
- **A market's row:** `place`, `market` and `tenor` (from the platform's registry), `number`,
  `days`, `index` (the platform's reference, never the mark), `point_value`, `terms_slot`,
  `target` (what the rule gives now, as a rebalance would work it out), `lots`, `entry`,
  `margin`, `equity` (at the index) and `notional`.
- **A holding's row:** `vault`, `number`, `owner`, `shares`, `waiting`, `asked`, `round`,
  `due` (dealt by the last settlement and not paid yet) and `worth` (its shares at the
  index now, rounded down).
- Money is raw test USDC, a size is thousandths of a lot, and an index millionths of its
  unit, as on the chain.
- **A prepared transaction** has the service's key as its payer and the visitor's as its
  one other signer. It holds the vault program's instruction and nothing else, apart from
  a first deposit, which has one instruction before it: the service sending the visitor the
  rent of their holding's account, which the program takes from the depositor. The service
  refuses what the chain would: a deposit under the vault's least, more than the address
  holds, a cancel with nothing waiting, more shares than are held, and a holding the last
  settlement has dealt and the keeper has not paid yet.
- **Limits:** it takes 120 requests to prepare a minute, counted whether or not one is
  prepared, since each reads the chain. It pays the rent of 60 first holdings an hour, and
  a prepared transaction waits a minute for its signature.
- **What it asks of the RPC.** The pages are answered from one reading for 20 seconds.
  After that a look is one small request, and the two requests of a reading follow only if
  a transaction has named the program, or after five minutes. So a position liquidated by
  the perps' keeper, or an index that has moved, shows within five minutes.

### 10.5 Keys

No key is added. Both are on the host for the first stage.

| Service | Key | What it signs |
| --- | --- | --- |
| `vaults-keeper` | the keeper's, as the plan's question 6 proposes | the fee of each step it sends, and the rent of a token account for an owner who has none |
| `vaults-api` | the quote service's own (`rfq`) | the fee of each visitor's request and the rent of a first holding, which does not come back: a holding's account is never closed |

The second is a new use of that key and is Ben's to accept (section 20 of the runbook).

### 10.6 The pages

| File | What it is |
| --- | --- |
| `site/zkpi/strategies/index.html`, `app.js`, `strategies.css` | the Strategies page: each vault with its rule in words, when it loses, a share's value at the last settlement, what waits, what it holds at the index, who holds what, the visitor's own holding, and the deposit, the cancel and the withdrawal |
| `site/zkpi/strategies/model.js` | what the page works out: the rule's words, the figures, and the check of a prepared request before the key signs |
| `site/zkpi/portfolio/index.html`, `app.js`, `model.js` | the Portfolio page: for the browser's address, its perps from the relayer, its stakes in contracts and options from the quote service with what each would receive, and its vault holdings. It only reads |

- **The check before a signature** (`checkRequest`): only the service and the visitor sign
  and the service pays; the last instruction is the vault program's, with exactly the data
  the page would have written for the request, the visitor as its first account and the
  vault shown as its second, and as many accounts as that instruction reads; a deposit names
  the token program where the program reads it; and the one instruction a deposit may have
  before it is the service sending the visitor lamports. The sheet's words are then made
  from what was read. The four transactions `vaults-api` prepared for the Rust test are
  kept (`site/test/fixtures/zkpi-vault-requests.json`), and the page's test passes each,
  refuses each as another request, and refuses each with any one bit changed in the count of
  signers, either signer, the vault, the program or the request's data.
- **The page does not check the addresses the program itself derives:** the holding, the
  waiting account and the visitor's token account. A browser has no curve arithmetic to hand
  to derive them with. The vault program refuses any that is not the vault's own or the
  depositor's, so a wrong one fails on chain and moves nothing.
- Every zKPI page has the two in its navigation, the terminal's page and the options page
  too. `deploy/zkpi/site.sh` puts them at `/strategies/` and `/portfolio/`.

### 10.7 The deploy

Two units, `whether-zkpi-vaults-keeper` and `whether-zkpi-vaults-api`, with the sandbox of
the other units that sign, the second on 127.0.0.1:3199 behind `/vaults/api/`.
`WHETHER_ZKPI_VAULTS_PROGRAM` is one more line of `zkpi.env`. Each of the two has
`ExecCondition=/usr/bin/test "${WHETHER_ZKPI_VAULTS_PROGRAM}" != ""`, so while the settings
name no vault program systemd passes the unit over and does not start it again. The install
does not start either until the address is there, does not count it among what is missing,
and the host's check says the vaults are not set up and does not fail for it. So a deploy of this release changes nothing on the host
but the pages, until Ben has deployed the vault program and written its address. This could
not be tried here: it rests on systemd, which this machine does not have.

### 10.8 Tests

- `program/services/src/vaults.rs`: the addresses and the instructions against the
  program's own reading of them, the largest step the curve fills inside a limit, a
  refusal's words.
- `program/services/tests/vaults.rs`, on a local SVM beside the perps program: the set-up's
  two vaults and a cap past the maker's bound refused; a yield lock through the crank's
  whole cycle, from two deposits through the API to a withdrawal through the gate over two
  settlements, with the index moving, a stray payment collected, every token counted and
  the one small request of an idle pass; a basket bought as far as each curve fills; every
  transaction the API prepares read instruction by instruction, with each refusal and each
  limit; the API's readings counted; a settlement that waits for fresh terms and an owner
  with no token account; and the first slate's caps with what the house's curve fills.
- `program/services/tests/kpi_localnet.rs`, the whole instance on a local validator: the
  vault program beside the two, `vaults-setup` making both vaults and refusing a cap that
  is too large, `vaults-keeper` and `vaults-api` as a host runs them, and a visitor with no
  SOL who deposits into both over HTTP and holds shares once the crank has settled, paid
  and traded. With the first stage's part it takes under a minute.
- `site/test/zkpi-strategies.test.mjs` and `zkpi-portfolio.test.mjs`: the two models and
  the pages as files.
- `tests/test_deploy_zkpi.py`: the two units, the nginx routes, the scripts and each
  command of the runbook's four new sections.

`program/run-zkpi-demo.sh` puts the pages up on this machine with the vaults made, the
crank and the service running, and a deposit of the test's own in each vault.

### 10.9 What differs from the plan and the brief, and what was decided here

1. **The API is a service of its own.** It could have been routes of the perps relayer,
   which already reads the perps program and prepares transactions, or of the quote
   service. Both are live. A change to either unit's command line would have restarted a
   running service with a setting that is not there yet. A third service is started only
   once the vault program has an address, so the release can be deployed first.
2. **It signs with the quote service's key.** The plan's question 6 covers the crank's key
   and says nothing of a key that pays for visitors. No key may be made for it without
   Ben. Of the keys on the host, the quote service's holds devnet SOL only and already pays
   visitors' fees and rent. It is Ben's to accept.
3. **A settlement is sent as soon as its epoch has begun,** and the random moment is the
   trade's. Section 6.2 of the plan says the crank's time is the keeper's choice inside two
   hours of the settlement. Paying a holding moves nothing a watcher could trade ahead of,
   so only the trade waits.
4. **The yield lock is traded again when its index is published again,** which is once an
   epoch, at a random moment within two hours of the crank seeing it. The crank sees it at
   its hourly reading. The plan says "set again each epoch".
5. **The keeper makes a token account for an owner who has none.** `docs/zkpi_vaults.md`,
   section 11, point 2, says a payment that cannot be made stops the vault's settlements.
6. **A gap under a hundredth of a lot is not traded.** After a trade the yield lock's value
   has moved by the spread and the fee, and so has its target, by a thousandth or two.
   Without this the crank would chase it.
7. **The pages show no chart and no past value of a share.** The chain keeps a share's
   value at the last settlement and not its past, and no service keeps a record of it yet.
   The combos of the plan's section 7 are on the options page, as two legs.
8. **`max_age_slots` is 1,500,000 in the runbook,** about two epochs at the slot time
   measured. It is a number no decision covers.
9. **Most of the basket cannot be bought as things are** (section 10.2). Three things
   would change that, each Ben's: a wider band than a hundredth, which is a change to the
   vault program; a tighter half spread from the house in those two markets, which is a
   setting of the cards; or a basket on markets the house quotes tightly. Until then the
   basket holds what fills and keeps the rest in cash.
10. **Approving a card is more than the one line.** The tests and the fixtures state which
    cards are approved, so that an approval cannot happen by accident. A commit that
    approves one brings them to the new list (section 21 of the runbook).
11. **Not done:** the Start page, the two rules on options, sealed shares, and a record of
    a share's value over time. The localnet test does not run a withdrawal: a settlement
    epoch is a week, and the SVM tests move the clock where a validator cannot.
