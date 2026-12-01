# Collateral, margin and other makers: the specification

Version 1.38, 25 November 2026. The rules are as Ben approved them on 11 November, with
the changes he asked for in the same message, and with two he made on 21 November: a
taker fee (section 4.9) and funding that goes with the roll (section 4.8). Package 1
(section 11), package 2 (section 13) and package 3 (section 12) are built. Nothing is
deployed.

Section 14 is the design of package 4, the member's running commitment. Ben asked on 22
November for the ring to be built on these rules, and approved that design the same day,
with the five changes to section 6 that section 14.8 lists. Where sections 6 and 14
differ, section 14 stands.

Package 5 is being built on `claude/ring-collateral`. Section 15 says what is built so far
and what the first trial on a localnet found. Section 16 says how the ring and the perps
program move money between them. It changes contract two, and Ben approved it on 22 November
2026. Since version 1.19 the first ring is removed from that branch (section 15.14).

Section 17 is a design Ben asked for and approved on 23 November 2026: every note of the
ring's authority is stated in the clear by the instruction that writes it, so that anyone
can open a position's note and liquidate it. It changes section 14 and four circuits. Its
first three steps are built (sections 17.9 to 17.11). The fourth is a new text of section
14.6, in section 17.12, which he approved the same day. All three of its proofs are built
(sections 17.14 and 17.15). Section 17.13 is what he decided on 24 November 2026 before
the third was: the auditor is given the account note's nullifier.

Section 18 is what Ben decided on 24 November 2026 of the numbers of section 8, and two
changes to the program that follow from it. He approved both the same day and both are
built (section 18.7). They change sections 4.3 and 4.10.

Section 19 is what he decided later the same day: that the fund is to double, its first capital,
that the first ring is not skipped, and that the full range of markets is hosted. It also
says what the services ask of an RPC that counts requests, and what was built so that they
fit the free plan the instance is on.

Section 20 is the risk vault of the venue specification, which Ben approved on 25 November
2026: a maker's pool opened to depositors, with the three choices he made the same day. It is
built, and changes one account's layout, the maker's, by growing it.

The simulator's first report is in section 13. It says the margins proposed below are
too small for the short tenors, and why. Read it before setting any of them. Section
13.12 has what Ben decided from it.

Version 0.1 of 10 November was the draft he read. He approved its rules and decided its
open points (section 9). Three parts were then written to his instructions and he has
not read their text: partial liquidation (section 4.5), the insurance fund (section
4.10), and what a keeper sees (section 6). A change to any rule here still needs his
approval, as for the two contracts of `docs/maker_stack_spec.md`.

The perps program holds no money (`docs/maker_build_notes.md`, section 3, points 8 and
9), and the first ring in `rings/` ran on a stand-in rule of its own
(`docs/privacy_rings.md`, section 3). This says what replaces both. It changes contract
two of `docs/maker_stack_spec.md`.

Every number marked "proposed" is a starting value. Section 8 says how the simulator
sets them. This is a design for a program that would hold real collateral. Whether and
where such a program may run is a question for counsel, and is not answered here.

## 1. What Ben has decided

On 10 November 2026:

- Margin is isolated: each position has its own.
- The initial margin is a multiple of the market's daily move per lot. The maintenance
  margin is half of it.
- A position is liquidated at maintenance, with a penalty.
- Funding is folded into a position at its next trade, from a running index.
- Other actors than the house must be able to make markets.
- In the ring a member trades at their limit, and the maker keeps any better fill.
- We run our own prover.
- No view keys. A member proves chosen facts to their auditor, and a maker proves
  chosen facts to members.

On 11 November 2026:

- The rules of section 4 are approved.
- Makers are admitted by the platform at first.
- A maker's pool is a public account.
- A keeper sees nothing of a liquidated position's member.
- Liquidation is partial, not all or nothing.
- A share of the protocol's revenue goes to the insurance fund. Ben finds the fund's
  first capital.
- Every fact of section 7 is to be proven in the end, in any order.

On 21 November 2026:

- A taker fee is charged, to grow the insurance fund and to earn the protocol what pays
  for hosting and a profit. It is 0.02 of a daily move a lot.
- Funding goes with the roll, not with the clock.
- The 1D tenor is offered with margin, as the riskiest place to trade. An active trader
  there minds their margin. An occasional trader belongs in the longer tenors.
- The 18 choices of section 12, with admission changed so that a maker the platform
  removes cannot admit itself again.

## 2. What exists and what does not

| Exists, tested | Does not exist |
| --- | --- |
| The fill rule, per market and tenor, for one house (`program/core`) | Any collateral, margin or liquidation |
| `daily_move` and `roll_per_day` per market and tenor, in the price file (`wat/fair.py`) | Either of them on chain |
| Funding as arithmetic: roll, premium and skew (`wat/funding.py`) | Funding parameters, a mark, or `apply_funding` in the program |
| A ring with a fixed margin per lot, no liquidation and one pool (`rings/`) | A maker other than the house |
| A simulator with informed flow (`maker/maker-sim`) | Margin or liquidation in it |

## 3. Who does what

Today one house key does everything. This splits it into four roles.

| Role | What it does |
| --- | --- |
| **The platform** | Lists markets. Publishes each market's terms: the value of a lot, the margin per lot, the roll, and a reference fair value. Adds the day's funding with the terms that roll a market's window. Holds the insurance fund. Admits makers. |
| **A maker** | Once admitted, funds a pool and publishes its own curve for the markets it chooses. Pauses its own markets. The house is the first maker and has no privilege over the others. |
| **A trader** | Trades against one maker's curve and posts margin. In the ring a trader is a member. |
| **A keeper** | Anyone. Triggers the mark and liquidations, and is paid part of a liquidation's penalty. |

The platform keeps a flag that opens admission to anyone who funds a pool. It starts
closed.

## 4. The rules

Prices are in millionths of the market's unit and sizes in thousandths of a lot, as
now. Money is raw USDC. Every amount rounds against the trader.

### 4.1 The value of a lot

Each market has a point value: the USDC one lot pays per one unit of price. The platform
sets it when it lists the market, and it never changes.

In the price snapshot of 11 November (`aomi-app/src/prices.json`, 85 markets) the daily
move runs from 0.0001 units for one market and tenor to 881 for another. So one point
value for every market would make a lot a very different amount of risk from market to
market.
What each market gets is decided when it is listed. The ring's test uses 1 USDC.

### 4.2 Margin

The platform publishes two numbers per market and tenor with each price update:

```
initial per lot     = k_init  × daily move × point value
maintenance per lot = k_maint × daily move × point value
```

Proposed: `k_init` 4 and `k_maint` 2. The daily move is the platform's own, from its
price file. A maker does not set margin.

- A position posts the initial margin for its size when it opens. That margin belongs to
  the position and to nothing else.
- A trader may add margin to a position at any time. A trader may take margin out while
  what stays is at least the initial margin at the current terms.
- The margin a position needs to stay open is the maintenance margin at the current
  terms, not at the terms it opened on. When a market's daily move rises, so does what
  every open position must hold.

### 4.3 The mark

A position is valued at the mark, never at one maker's price.

```
mark = the median of: the platform's reference fair value,
                      and each maker's fair value that is not stale
```

With the house as the only maker the mark is the house's fair value. With two or more,
no single maker can move it past the others. The program computes it from the published
values when a keeper asks. It moves by at most a set number of daily moves per update
(proposed: 3), so one bad publication cannot liquidate a market.

Since 24 November 2026 (section 18.3): when the platform's terms carry a later issue day,
the window has rolled. The mark first moves by the roll the platform published for the
day that is ending, which is what funding charges in the same instruction, and the limit
is on what is left.

### 4.4 What a position is worth

```
equity = margin
       + side × (mark − entry) × lots × point value
       − side × (funding index now − funding index at entry) × lots × point value
```

`side` is +1 for a long and −1 for a short. A position's entry in the ring is the
member's limit.

### 4.5 Liquidation

A position may be liquidated when its equity is below its maintenance margin. A
liquidation closes only as much of it as brings the rest back to health.

1. Any keeper may call it.
2. The size to close is the smallest that leaves the rest with at least its initial
   margin at the mark, after the penalty on the part closed:

   ```
   to close = (initial per lot × lots − equity) / (initial per lot − penalty per lot)
   ```

   rounded up to a thousandth of a lot.
3. It is never less than a set share of the position (proposed: a fifth), so a position
   is not closed in crumbs.
4. The whole position closes instead when the size to close is the whole of it, or when
   what would be left is under a set size (proposed: a tenth of a lot).
5. The part closed fills against its maker's curve, like any trade. If the curve refuses
   (paused, stale, or at its cap), it closes at the mark and the maker takes it.
6. The penalty is charged on the part closed only: proposed half a daily move per lot.
   Half goes to the keeper and half to the insurance fund.
7. The rest of the position stays open with the margin that is left, the same entry, and
   its funding settled to now. It may be liquidated again if it falls below maintenance
   again.
8. When the whole position closes, what is left after the penalty goes back to the
   trader. If nothing is left and the position still owes, the insurance fund pays the
   maker the difference. If the fund is empty, the maker bears it.

The part closed fills at the curve and not at the mark, so the rest can end a little
short of its initial margin. That is allowed: the test for the next liquidation is
maintenance.

### 4.6 A maker's pool

A maker is the other side of every trade on its curve, so it posts collateral too. Each
maker has one pool, a public account. What it must hold:

```
owed     = for each of its markets:
             max(0, traders' net lots × mark − traders' basis) × point value
required = for each of its markets: |inventory| × initial per lot, plus owed
floor    = for each of its markets: |inventory| × maintenance per lot, plus owed
```

The basis is the sum of `side × lots × entry` over open positions. It is public, because
every fill is. `owed` counts losing positions against winning ones. That holds because
each loser's loss is covered by its own margin, which liquidation keeps true.

- A maker's trade that adds to its exposure fills only while its pool is at least
  `required`.
- A maker takes money out only while what stays is at least `required`.
- A profit at close is paid from the maker's pool. A loss is paid into it.

### 4.7 When a maker's pool falls short

When a maker's pool is below its `floor`:

1. Its markets fill only trades that reduce its exposure.
2. Any keeper may close traders' positions against it at the mark, the largest winners
   first, until the pool is back above the floor. A trader closed this way is paid in
   full from the pool and loses nothing but the position.
3. If the pool cannot pay a position in full, the insurance fund pays the difference.
4. If the fund is empty, what is left is shared among that maker's winning positions in
   proportion. No other maker's traders are touched.

### 4.8 Funding

**Funding goes with the roll.** Ben decided this on 21 November 2026. A market prices a
window of days, and once a day that window moves on. Its price moves with it, by about
the roll. Funding exists to cancel that move, so the two must arrive together.

- The platform's terms name the issue date they price from. When `publish_terms` brings
  a later issue date, it first adds a day's rate to the market's funding index, and then
  sets the new terms and the mark. One instruction does both.
- The rate is the one published for the day that is ending: the roll of the terms in
  force until then, and the skew at the open interest then.
- Terms published again on the same issue date add no funding. An earlier issue date is
  refused. A day that was missed is not made up.
- There is no `apply_funding` instruction, and no clock decides when funding is added.
  As first written, anyone could add it once the clock was in a new UTC day. On the
  host's first ten days the price file of a new issue date came 80 to 492 minutes after
  midnight, so one side paid for a move the price had not yet made (section 13.4).
- It does not pay accounts one by one. Each position settles the difference in the index
  when it is next touched: a trade, added margin, a close or a liquidation.

```
rate = roll + skew        price units per lot per day; positive means longs pay
```

- **Roll** is `roll_per_day` from the platform's price file, published with the terms.
- **Skew** is `skew_term` of `wat/funding.py`, computed by the program from its own open
  interest. Its two parameters are set per market by the platform.
- **Premium** is left at zero. It pulls a traded mark toward fair value, and here the
  mark is made from fair values.

Funding moves between a position and its maker's pool.

### 4.9 Fees

As `docs/execution_design.md`, section 5, has them, with two things added.

- **A share of what the protocol takes goes to the insurance fund** (section 4.10).
- **The taker fee is charged.** Ben decided this on 21 November 2026: a fee on trades, to
  grow the insurance fund and to earn the protocol what pays for hosting and a profit.
  Every trade pays it, on every lot filled, an open and a close alike. The insurance
  fund takes its share while it is below its target. The rest goes to the protocol's
  treasury, a public account that only the platform takes from.

The fee is an amount per lot, which the platform publishes for each market and tenor
with its margins. It is not a share of notional, as the execution design had it. A
weather price can be near zero or below it, a temperature in Celsius for one, and a
share of that is nothing or less. The platform sets the amount as it sets a margin: a
multiple of the market's daily move, or a share of notional where a market has one.

No rate is set here. A liquidation pays its penalty and no fee. A position closed
against a short pool pays none, since its trader did not ask to trade. The priority fee
of the execution design belongs to the house bundle and is not charged by this program.

### 4.10 The insurance fund

One fund for the whole platform, a public account the platform holds.

- **What goes in.** Half of every liquidation penalty. A share of the protocol's
  revenue: the taker fee and the priority fee. Proposed: a fifth of both, while the fund
  is below a target size, and nothing above it. The first capital, which Ben finds.
- **What comes out.** What a liquidated position still owes its maker once its margin is
  gone (section 4.5). What a maker's pool cannot pay a trader (section 4.7).
- **Nothing else.** The platform cannot take money out of it for any other purpose.

Until the first capital is in, the fund starts at zero and the last lines of sections
4.5 and 4.7 apply: the maker bears a position's shortfall, and a maker's shortfall is
shared among its own winning positions.

Since 24 November 2026 (section 18.2): the platform sets the fund's target and its two
shares of revenue, one below the target and one from it up, with `set_fund`, at any
time. The fund's share below the target starts at a tenth. The target follows open
interest. The platform still takes nothing out of the fund.

## 5. Changes to contract two

### State

| Account | New or changed | Fields |
| --- | --- | --- |
| Platform config | changed: was the house's | the platform key, the USDC mint, whether admission is open, the insurance fund's account, its target and its two shares of revenue, below the target and from it up, the treasury's account |
| Market terms, per market and tenor | new | point value, initial and maintenance margin per lot, the taker fee per lot, roll per day, reference fair, mark and the slot it was set, funding index, the skew parameters |
| Maker, per maker | new | the maker's key, whether it is admitted, whether the platform took its admission away, its pool's account, the sequence of its last update |
| Maker market, per maker, market and tenor | changed: was per market and tenor | every field contract two lists now, plus the traders' basis |
| Position, per trader, maker, market and tenor | changed | lots, entry, margin, the funding index at entry |

A market's account is found by maker, market and tenor. An update's sequence is per
maker.

### Instructions

| Instruction | Who | What it does |
| --- | --- | --- |
| `list_market`, `publish_terms` | the platform | lists a market with its point value; sets the margin per lot, the roll and the reference fair, and adds a day's funding when the issue date has moved on (section 4.8) |
| `admit_maker`, `set_admission_open` | the platform | admits a maker, or takes admission away, which only the platform undoes; opens admission to anyone else |
| `fund_pool`, `withdraw_pool` | a maker | section 4.6 |
| `open_market(market, tenor, settings)` | an admitted maker | starts quoting a listed market, with its own fill settings inside the platform's bounds |
| `publish_update`, `set_paused` | a maker | as now, for its own markets only |
| `trade(maker, market, tenor, ...)` | anyone | as now, and moves margin: posts it on an increase, settles profit, loss and funding on a decrease |
| `add_margin`, `remove_margin` | the trader | section 4.2 |
| `update_mark(market, tenor)` | anyone | section 4.3 |
| `liquidate(position)` | anyone | closes part of a position, or all of it, by section 4.5 |
| `reduce_maker(maker, position)` | anyone | section 4.7 |
| `fund_insurance` | anyone | pays into the insurance fund |
| `set_fund` | the platform | sets the insurance fund's target and its share of revenue below the target and from it up (section 18.2). It moves no money |
| `withdraw_treasury` | the platform | takes what the protocol has earned out of the treasury, and nothing out of the insurance fund |
| `TradeRing`, `CloseRing` | the registered ring | a member of the ring opens and closes a position against one maker's market, by the same rules (section 16) |

A maker whose admission is taken away fills only trades that reduce its exposure. Its
pool stays bound by section 4.6 until its markets are flat.

The fill rule, its arithmetic and its conformance cases do not change.

## 6. The ring under these rules

- **A position names its maker.** Its data gains the maker and the funding index at
  entry. Its amount is still its margin.
- **A maker's pool is a public account of the perps program,** not notes in the ring.
  The program checks it against `required` on every instruction, with no proof. So a
  close moves a public amount between the pool and the ring: the profit out of the pool,
  or the loss into it.
- **A close shows the profit or loss it paid.** With the fill already public, a close
  can then always be matched to its open. Who holds the position stays hidden, and so do
  a member's balance and their other positions.
- **A keeper sees nothing of the member.** A position's data holds its terms and one
  more value: a commitment to its member and its close key together. A keeper who opens
  the note reads the terms and that commitment. The commitment is different for every
  position, so it names no one and links no two positions.
  - After a partial liquidation the keeper writes the smaller position with the same
    commitment. The member still closes it with the same secret.
  - After a whole liquidation, what is left goes into a note that only the position's
    close secret can claim. The member claims it into their own balance later.
  - A position closed by `reduce_maker` is paid the same way.
- **Circuits.** Trade and close change to carry the maker, the point value, funding and
  the commitment. Four are new: adding or removing margin, liquidation (part or all, and
  provable only when the equity is below maintenance at the published mark),
  `reduce_maker`, and the claim of what a liquidation left.
- **Left out of this version, in the ring:** adding to an open position, and a member
  closing part of one. A member opens from flat and closes whole.

## 7. Proving facts

No view keys. Each fact is a proof of its own. Ben wants all of them in the end, in any
order.

| Fact | Who proves it, to whom | What it takes |
| --- | --- | --- |
| A maker's pool covers what it owes | the maker, to everyone | Nothing: the pool is public and the program enforces it. |
| The insurance fund's balance | the platform, to everyone | Nothing: a public account. |
| This position is mine, and these are its terms | a member, to their auditor | One small circuit over one position note. |
| This trade on chain was mine | a member, to their auditor | The same circuit, naming the transaction. |
| These are all my positions, and their total is X | a member, to their auditor | The proof must show nothing was left out. That needs a running commitment to each member's positions, which every trade, close and liquidation updates. |

The order followed here is smallest first: the member's proof of one position, then of
one trade, then of all positions. The last one touches every circuit of section 6,
because each must update the member's running commitment. So its design is settled
before those circuits are finished, even though it is built last.

## 8. Setting the numbers

| Number | Proposed | What decides it |
| --- | --- | --- |
| `k_init`, `k_maint` | 4 and 2 daily moves | The share of liquidations that end with the margin gone. Target: fewer than 1 in 1,000. |
| Liquidation penalty | half a daily move per lot | Enough to pay a keeper's transaction many times over, and no more. |
| Least share closed in a liquidation | a fifth of the position | Few enough steps that a falling position is not liquidated every update. |
| Least size left open | a tenth of a lot | Above what a keeper's transaction costs to close. |
| Mark's largest move per update | 3 daily moves | Never binds on a real forecast change in the history. |
| The fund's share of revenue, and its target | a fifth, target not proposed | What the fund pays out in the simulator's worst weeks. |
| The taker fee per lot | 0.02 of a daily move, which Ben accepted on 21 November 2026 | 8% of the least half spread. It costs about an eighth of fills in the simulator's assumed flow (section 13.7). |
| Point value | per market, at listing | Section 4.1. |
| Skew parameters | not proposed | No funding parameter is set anywhere yet. Fitted once there is flow. |

The simulator gains margin, the mark and liquidation, and reports for each setting how
often a position is liquidated, how much of it, how often the margin runs out, and what
the insurance fund pays. Forecast releases are where a weather price jumps, so the
release days of the captured week matter most. The numbers are set from that report and
not before.

Section 13 is that report, on the host's first ten days. Its section 13.9 has what it
would put in this table.

## 9. What Ben decided on 11 November, and what is left

| Question | Decision |
| --- | --- |
| The rules of section 4 | Approved. |
| Who may be a maker | Makers the platform admits, with a flag that opens it later. |
| Where a maker's pool sits | A public account. |
| What a keeper may see of a liquidated member | Nothing. |
| Whole or partial liquidation | Partial. Section 4.5 was written to this after he approved. |
| The insurance fund | A share of protocol revenue goes to it. Ben finds the first capital. Section 4.10 was written to this after he approved. |
| The first fact to prove | No preference. All of them, in the end. |

Left for Ben:

1. **Read sections 4.5, 4.10 and 6,** which were written after his approval.
2. **The proposed numbers of section 8,** once the simulator reports on them.
3. **Each market's point value,** when it is listed.
4. **The fund's first capital, its target and its share of revenue.**
5. **The taker fee per lot,** for each market and tenor (section 4.9).
6. **The margins by tenor,** and at 1D most of all (sections 13.9 and 13.12).
7. **The fund's share of the fee, its first capital and its target** (section 13.9).
8. **The mark's largest move** (section 13.5).

## 10. Order of work

1. **The rules in whole numbers.** Margin, equity, the mark, the funding index,
   liquidation and a maker's cover in `program/core`, with a Python reference and
   conformance cases, as the fill rule has. First and alone: everything else depends on
   it.
2. **The simulator** with those rules, and the report of section 8.
3. **The Solana program:** the accounts and instructions of section 5, on a local SVM.
4. **The design of the member's running commitment** (section 7), before the ring's
   circuits are finished.
5. **The ring:** the changed circuits and the new ones, on a localnet.
6. **The proofs of facts,** smallest first.

Packages 3 and 4 can run side by side after package 1. Nothing is deployed by any of
them.

## 11. Package 1, as built

Built on 11 November 2026: the rules of section 4 in whole numbers, twice.

- `wat/collateral.py` is the reference, in Python's whole numbers.
- `program/core/src/collateral.rs` is the same rules in the program's own crate, beside
  the fill rule, which it does not change.
- `python -m wat collateral` writes 455 cases to `tests/fixtures/collateral_cases.json`:
  inputs and results for every rule, the edges of this document among them. The Rust
  code gives exactly the same result for every case, a refusal included. A Python test
  fails if the file is not what the reference writes today.

Every number section 8 calls proposed is passed in. None is a constant in the code.

Nothing holds money yet: there is no account, no instruction and no token in any of it.
The Solana program, the ring, the simulator and the maker are untouched.

**Where the rules needed an interpretation.** Each of these is a choice this document
did not spell out. Ben has not confirmed them.

1. **Taking margin out** (4.2). What stays must be at least the initial margin both as
   margin and as equity. Without the second, a losing position could take out money its
   loss had already used.
2. **Adding to a position.** It is refused while the position is below maintenance. The
   entry becomes the average of the two fills, rounded against the trader. Funding so
   far is settled first.
3. **Closing a part.** The part closed takes its share of the margin by size. If it lost
   more than that share, the difference comes off the margin of the rest.
4. **The mark** (4.3). With an even count the median is the mean of the middle two,
   rounded down. A market's first mark is not held to the largest move.
5. **The size a liquidation closes** (4.5) comes from the mark, as written. Because each
   amount rounds against the trader, the rest can end up to three raw USDC (0.000003
   USDC) under its initial margin even when the fill is at the mark.
6. **A partial liquidation that loses more than the whole margin,** because the curve
   filled far from the mark. The rest stays open with no margin and can be liquidated
   again. What it still owes goes to the insurance fund, then the maker.
7. **The penalty** is never more than what is left. An odd raw USDC goes to the
   insurance fund, not the keeper. A partial liquidation returns nothing to the trader.
8. **The curve refuses** (4.5, step 5) is read as: any refusal, or a fill of less than
   the whole part. The whole part then closes at the mark.
9. **A maker that falls short** (4.7, step 4). "In proportion" is read as: each winning
   position is paid the same share of its profit, which is what the pool and the fund
   hold over what the maker owes in all. Its margin always comes back whole. A winner
   closed later can be paid a larger share, once losing positions have paid in.
10. **Largest winners first** (4.7, step 2) is not in these rules. It needs every
    position to be seen at once, which the program cannot do for positions in the ring.
    It is left to the instruction, and may not be enforceable there.
11. **Funding** (4.8). One day's rate is added per call. A day that was missed is not
    made up. The skew's power is fixed at two, as `wat/funding.py` has it by default.
12. **A maker adding exposure** (4.6) is checked against what its pool must hold after
    the trade, not before.

## 12. Package 3, as built

Built on 20 November 2026: the Solana program with the accounts and instructions of
section 5, on a local SVM. The taker fee and the change to admission were added on 21
November, after Ben's answers below. It is deployed nowhere.

- `program/collateral` is the program (`whether-perps-collateral`). Every amount it
  moves comes from `program/core/src/collateral.rs`, and every price from the fill rule
  beside it. It adds no arithmetic of its own.
- `program/collateral-tests` runs its SBF build on LiteSVM, with a mint made inside the
  tests. `./build-sbf.sh` now builds both programs.
- 361 of the 455 cases of package 1 are carried out by an instruction on the SVM and
  compared with what the chain then holds: the position, and where every unit went. The
  rest are of rules no instruction calls alone (equity, a margin per lot, the revenue
  share) or of three refusals that no instruction can be asked for.
- 24 more tests cover who may send each instruction, what each refuses, and the paths
  of section 4 end to end: a profit paid from the pool and a loss into it, a fill that
  closes and opens the other way, margin added and taken out, the median mark with a
  stale maker and its largest move, funding folded in at the next trade, a partial
  liquidation and then the rest, a shortfall paid by the insurance fund and then borne
  by the maker, a pool below its floor and `reduce_maker` in full and in proportion,
  the ring, a maker's totals against the sum of its markets, the taker fee on an open,
  a close and a fill that does both, its split between the fund and the treasury below
  the fund's target and at it, and who takes the treasury.
- The fill rule is unchanged: all 980 fill cases go through a trade that posts margin,
  882 priced to within one millionth and 98 refused.
- A first trade, which opens the position's account and moves the margin, used about
  28,000 compute units with no fee and about 32,000 with one.

Every number section 8 calls proposed is passed in by the platform. None is a constant.

**Where the instructions needed a choice.** Each of these is something this document
did not spell out. Ben answered them on 21 November 2026. He confirmed 1 and 4 by name
and changed 15: "we should have a fee charged to grow the insurance fund and protocol
earnings to pay for hosting costs and make money". Of the rest he said "All other
choices I agree with", in answer to a list that proposed them as built except 8, which
it proposed to change. They are written here as they now stand.

1. **A new program beside the old one,** not a change to it. The ring and the instance
   prepared for devnet call `program/solana`, whose accounts this would have changed
   under them. They keep working, and the old program goes when the ring is moved to
   these rules (package 5). Confirmed by Ben on 21 November 2026: "go with a new
   program".
2. **Where the money sits.** Each maker has two token accounts at addresses only the
   program can sign for: its pool, and a margin vault that holds the margins of every
   position against that maker. The insurance fund is a third. A position's margin is
   a figure in the position's own account, backed by the vault. It is not a token
   account of its own.
3. **The mint** is named once, at `initialize`, and may be under the token program or
   Token-2022. It must be a plain mint, with no extension: a transfer fee or hook would
   make what arrives differ from what was counted.
4. **What a pool must hold is kept as running totals** in the maker's account
   (`required`, `floor` and `owed` of section 4.6), because no instruction can read
   every market of a maker. A market's part is computed again by every instruction that
   changes what it depends on. So `publish_terms` and `update_mark` take the accounts of
   every maker in the market, each once, in the order of their addresses, and a market
   and tenor has at most 12 makers. Confirmed by Ben: "a limit of 12 makers is fine for
   now".
5. **`publish_terms` also sets the mark,** so new terms and the mark they imply take
   effect together. `update_mark` is for a maker's new fair value in between.
6. **What `publish_terms` carries:** the initial margin, the maintenance margin, the
   penalty and the taker fee per lot as amounts, the least share and least size of a
   liquidation, the mark's largest move as a price, the roll, the skew's scale and cap,
   the reference fair value, and the issue date the terms price from, as a day since
   1970 UTC. The program does not compute a margin from a daily move. The point
   value, the floor and the bounds on a maker's settings are set at `list_market` and
   never change.
7. **A maker's own settings** are its convex inventory, slot cap, surge and inventory
   limit. The floor is the market's. The platform's bounds are a largest inventory
   limit and a largest slot cap.
8. **Admission.** The platform admits a maker and takes admission away. While admission
   is open a maker may also admit itself, unless the platform took its admission away:
   then only the platform admits it again. As first built, a maker could undo the
   platform's removal by admitting itself. That was changed on 21 November.
9. **A trade.** A maker's curve fills only what reduces it while the maker is not
   admitted or its pool is below `required`. After a fill that added to its exposure
   the pool must still hold `required`, or the trade is refused (interpretation 12 of
   section 11). A fill larger than the position closes it and opens the other way at
   the same price. A position's account stays, at zero lots, when it is closed.
10. **A close the pool cannot pay is refused.** It waits for the pool to be funded or
    for `reduce_maker`.
11. **Liquidation.** The penalty's half goes to a token account of the keeper's. What a
    whole liquidation leaves goes to any token account that holds for the position's
    trader, which the keeper names. A maker whose curve may only reduce is priced as a
    paused one, so the part closed leaves at the mark.
12. **`reduce_maker`** closes any winning position while the pool is below `floor`.
    Largest first is not enforced, as interpretation 10 of section 11 foresaw.
13. **Funding** goes with `publish_terms`, as section 4.8 now has it. The first terms of
    a market set its issue date and add no funding, since nothing was open. As first
    built, `apply_funding` took its day from the cluster's clock. That instruction is
    gone and its number is not used again. The skew is on the open interest of every
    maker in the market, the ring's members included.
14. **`TradeRing` takes more accounts** than before: the terms, the maker and the
    maker's pool, with the market. As first built it moved no money, charged no fee, and
    left a member out of the traders' net lots and basis, because the program did not
    know a member's entry. Section 16 replaced all three on 22 November 2026: section
    16.7 has it as built.
15. **The taker fee,** as section 4.9 now has it. `trade` charges the published amount
    per lot on every lot filled, rounded up to a whole unit of the mint, after the
    position's own money has moved. The trader pays it from their own token account, so
    a trader who holds the margin and not the fee does not trade. The insurance fund
    takes `revenue_share` of it and the treasury the rest. The treasury is a fourth
    token account, held as the insurance fund is, and `withdraw_treasury` pays the
    platform from it, to any token account it names. A fee per lot is not negative and
    not more than the initial margin per lot. The amount, the size and the split come
    from `requirement` and `revenue_share` of package 1: the program still adds no
    arithmetic. As first built no fee was charged. No amount is proposed yet, and a
    market published with a fee of zero charges none.
16. **The age of the mark is not checked.** A position is valued at the last mark,
    however old. A keeper is expected to update it.
17. **The upgrade authority initializes the program,** as before, naming the platform,
    and its first instruction makes the insurance fund and the treasury.
    No instruction changes the platform's key or the mint afterwards.
18. **Who pays for accounts:** the trader for a position, the maker for a market it
    opens, and the platform, or a maker admitting itself, for the maker's account and
    its two vaults.

Not built here: everything of the ring (packages 4 and 5).

## 13. Package 2, as built, and what it says of the numbers

Built on 21 November 2026: the simulator with the rules of section 4, and its first
report.

- `maker/maker-sim/src/collateral.rs` holds every simulated position to the rules. It
  calls `program/core/src/collateral.rs`, the functions the Solana program calls, and
  computes no amount of its own. It keeps the house's pool, the insurance fund, the
  treasury, a keeper's account and every position's margin as balances, and each report
  says whether they still add up to what the session began with.
- `maker sim --collateral on` is one session. `maker margins` is the same at every point
  of a grid of the numbers, over a captured log or a synthetic capture
  (`maker/README.md`).
- Without `--collateral` the simulator is as it was. On the capture below its report is
  the same bytes as before the change.
- A liquidation, and a winner closed against a short pool, is logged as a `paper.fill`,
  like any fill. No event type was added, so contract one is unchanged and the simulated
  session still replays.
- Tests: the two books agree on every position, a session replays, a move past
  maintenance liquidates in part, a move past the margin is paid by the fund and then
  the house, the mark's limit, the fee and its split, a pool that cannot cover a trade,
  winners closed against a short pool in full and in proportion, and funding at midnight
  against funding with the roll.

### 13.1 What it was run on, and what is assumed

The host's own log from 11 November 14:44 UTC to 21 November 13:23 UTC: 134 price
files, 850 markets and tenors, ten changes of issue date, a tick a second. It is copied
to `reports/capture` on the Mac mini and is not in the repository.

The prices are real. The flow is assumed, as in `docs/maker_tuning.md`:

- Traders arrive at the rate the quoting rule assumes. Each opens one lot, posts the
  initial margin and no more, holds for two days on average, and closes.
- **A trader never adds margin to a losing position.** So liquidations are as frequent
  as this flow can make them.
- A keeper acts within a second of every change of the mark or of funding.
- There are no informed traders unless a table says so, and the house is the only maker.
- Every market's point value makes one daily move of one lot worth the same amount when
  it is listed. Money below is in lots times that amount.

A run opens about 3,000 positions, 300 a tenor. The tables on the level of the margin
average two seeds. So for one tenor, 0.2% is one or two positions, and "0.0%" means
none in about 600. This cannot show that 1 in 1,000 is met for a single tenor. It can
show where it is missed. Ten days in November are also one kind of weather.

### 13.2 How far fair value steps

This table has no flow in it. It is how far the platform's fair value moved from one
price file to the next, in the daily moves the earlier file gave. A roll is a change of
issue date, when the window a market prices moves on a day, less the roll the earlier
file published.

| Tenor | Within a day: median | 99th percentile | largest | At a roll: median | 99th percentile | largest |
| --- | --- | --- | --- | --- | --- | --- |
| 1D | 0.03 | 0.85 | 4.08 | 2.01 | 18.68 | 1,759 |
| 3D | 0.06 | 1.48 | 3.94 | 1.43 | 7.95 | 13.61 |
| 1W | 0.10 | 2.42 | 5.64 | 0.99 | 6.38 | 8.96 |
| 2W | 0.06 | 1.68 | 6.91 | 0.66 | 3.89 | 5.63 |
| 1M | 0.04 | 1.28 | 4.06 | 0.42 | 3.03 | 5.42 |
| 3M | 0.03 | 1.05 | 3.53 | 0.41 | 3.04 | 5.11 |
| 6M | 0.03 | 1.05 | 4.94 | 0.39 | 2.49 | 4.95 |
| 1Y | 0.02 | 0.78 | 3.48 | 0.20 | 2.16 | 4.68 |
| 2Y | 0.02 | 0.71 | 3.56 | 0.17 | 2.15 | 4.25 |
| 5Y | 0.01 | 0.64 | 2.98 | 0.16 | 2.08 | 3.35 |

Within a day a price rarely moves two daily moves. At a roll a short tenor moves one to
two daily moves at the median with the roll already taken off, and far more in the
tail. The margin is a multiple of the daily move, so the roll is where it is tested.

### 13.3 The level of the margin

Maintenance is half the initial margin in every row. "Margin gone" is the share of
positions opened whose close, forced or not, found the margin spent and the position
still owing. The target of section 8 is under 0.1%.

| Initial, maintenance | Funding | Liquidated at least once | Margin gone | Cost to the fund and the house | Its worst day |
| --- | --- | --- | --- | --- | --- |
| 4, 2 | at midnight | 16.8% | 4.66% | 329 | 306 |
| 4, 2 | with the roll | 14.6% | 2.69% | 270 | 272 |
| 6, 3 | at midnight | 10.8% | 1.59% | 208 | 293 |
| 6, 3 | with the roll | 9.1% | 1.35% | 187 | 259 |
| 8, 4 | at midnight | 7.1% | 0.81% | 175 | 287 |
| 8, 4 | with the roll | 6.3% | 0.63% | 159 | 250 |
| 12, 6 | at midnight | 3.9% | 0.20% | 151 | 283 |
| 12, 6 | with the roll | 3.5% | 0.25% | 136 | 243 |
| 16, 8 | at midnight | 2.3% | 0.10% | 143 | 282 |
| 16, 8 | with the roll | 2.3% | 0.10% | 126 | 242 |
| 24, 12 | with the roll | 1.4% | 0.03% | 121 | 241 |
| 32, 16 | with the roll | 1.2% | 0.05% | 123 | 240 |

**The proposed 4 and 2 miss the target about fifty times over.** Nearly all of it is on
three tenors. Margin gone by tenor, with funding at the roll:

| Initial margin | 1D | 3D | 1W | 2W | 1M | 3M | 6M | 1Y | 2Y | 5Y |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 4 | 11.4% | 6.3% | 2.2% | 1.3% | 0.3% | 0.3% | 0.7% | 0.5% | 0.0% | 0.2% |
| 6 | 6.8% | 3.1% | 0.8% | 0.2% | 0.3% | 0.0% | 0.0% | 0.0% | 0.4% | 0.0% |
| 8 | 3.4% | 1.3% | 0.6% | 0.0% | 0.0% | 0.2% | 0.0% | 0.0% | 0.0% | 0.0% |
| 12 | 1.8% | 0.3% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% |
| 16 | 0.9% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% |
| 24 | 0.3% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% |
| 32 | 0.4% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% | 0.0% |

Positions liquidated at least once, with funding at the roll:

| Initial margin | 1D | 3D | 1W | 2W | 1M | 3M | 6M | 1Y | 2Y | 5Y |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 4 | 24.2% | 24.0% | 25.3% | 18.8% | 12.3% | 9.0% | 8.8% | 4.3% | 4.8% | 2.3% |
| 8 | 16.4% | 12.4% | 12.5% | 6.1% | 1.7% | 2.1% | 2.6% | 0.9% | 1.3% | 0.2% |
| 16 | 10.0% | 5.1% | 4.0% | 0.2% | 0.2% | 0.0% | 0.4% | 0.0% | 0.2% | 0.0% |

- No margin tried brings the 1D tenor to the target: one position in 250 to 400 still
  loses all of it at 24 and 32 daily moves.
- From two weeks out, with funding at the roll, 8 and 4 lose no margin in these runs
  but one position.
- The worst day costs about the same at every level: 240 to 306. It is one event, in
  one seed (section 13.4, the third cause). More margin does not touch it.

### 13.4 Why the short tenors fail

Three causes, each in the price file or in when things happen, and none of them cured
by a larger multiple.

**1. The published roll is an estimate, and a rough one for short windows.** Funding
exists to cancel the change in price when a window rolls. The price file's
`roll_per_day` takes the day that enters the window to be worth its climate normal plus
the window's present departure (`wat/fair.py`). It does not use the forecast for that
day, which the model has for every tenor up to two weeks. Over the ten rolls, across
all markets, the published roll and the change at the roll have a correlation of 0.5 to
0.7. What the roll leaves uncancelled, at the median, by kind of market at 1D:

| Kind | The roll published | The change at the roll | What is left after the roll |
| --- | --- | --- | --- |
| Mean temperature | 2.03 | 1.54 | 2.01 |
| Wet bulb | 2.47 | 1.45 | 2.40 |
| Heating degree days | 4.17 | 2.79 | 4.11 |
| Wind cubed | 3.73 | 2.13 | 3.00 |
| Sunlight | 2.02 | 1.71 | 1.95 |

All in daily moves. At 1D the roll leaves more than it takes off: funding charged from
it moves a position further than the price does. At one week it helps (0.96 left of
1.55 for mean temperature). A long or a short pays this residual every day it is held.

**2. Funding and the roll happen at different moments.** The program adds a day's
funding once the clock is in a new UTC day (section 4.8), and a keeper is paid nothing
to wait. The price file that rolls the window arrived 80 to 492 minutes after midnight
on these ten days, about 115 at the median. For those two hours one side has paid for
a move the price has not made. With 4 and 2 that alone takes margin gone from 2.69% to
4.66%. The rows "with the roll" apply funding when the issue date changes. When this
was run no instruction did that. Ben has since made it the rule (section 4.8).

**3. A daily move can fall to almost nothing, and the margin with it.** On 12 November
the Sierra Nevada precipitation market at 1D went from 0 to 42.3. Its daily move the
day before was 0.02, so that is 1,759 daily moves. A market for degree days out of
season does the same. The margin per lot is a multiple of the daily move, so it was
close to nothing when the weather came back. One short position there is the worst day
in every row of section 13.3. For precipitation at 1D the daily move one day on ran
from 0.08 to 507 times the day before's (the 5th and 95th percentiles of 20 rolls).

### 13.5 A wave of liquidations, and the mark's limit

**A liquidation fills against its maker's curve (4.5, step 5), and the curve treats a
wave of them as a swarm.** Positions liquidated in one slot each get a worse price than
the last: in a test, two and a half daily moves against a margin of four leave the
first position liquidated with most of its margin and the ninth with none, because its
exit was two and a quarter daily moves from the mark. A what-if that is **not the
approved rule**, in which the part closed leaves at the mark and the maker takes it:

| Exit | The mark's largest move | Liquidations | Margin gone | Cost to the fund and the house |
| --- | --- | --- | --- | --- |
| At the curve | 3 | 554 | 3.06% | 409 |
| At the curve | none | 546 | 2.89% | 407 |
| At the mark | 3 | 520 | 2.10% | 275 |
| At the mark | none | 511 | 2.40% | 371 |

One seed, 4 and 2, funding with the roll. Leaving at the mark takes about a third off
the margin lost. It moves that cost to the maker, who takes the position at a price the
curve would not have given.

**The mark's limit binds, and protects nothing.** Section 8 asks that it never bind on a
real forecast change.

| The mark's largest move | Updates it held short | The longest a mark was behind | Margin gone |
| --- | --- | --- | --- |
| 3 | 967 | 908 s | 3.06% |
| 6 | 178 | 424 s | 2.89% |
| 10 | 39 | 242 s | 2.89% |
| 20 | 9 | 121 s | 2.89% |

A keeper here moves a held mark again after 60 seconds. The limit is on one update and
says nothing of how soon the next may come, so it delays a move by as long as a keeper
waits and no longer. At 3 it held 967 updates in ten days, every one a real change.

### 13.6 What is assumed of traders

4 and 2, funding with the roll, one seed.

| Margin posted, times the initial | Days held, on average | Liquidated at least once | Margin gone |
| --- | --- | --- | --- |
| 1 | 1 | 8.9% | 1.98% |
| 1 | 5 | 21.6% | 4.25% |
| 1.5 | 1 | 3.9% | 1.27% |
| 1.5 | 5 | 10.4% | 2.79% |
| 2 | 1 | 1.6% | 0.72% |
| 2 | 5 | 6.1% | 2.09% |

A trader who posts twice what is asked is liquidated a third as often. Margin gone falls
less, because it comes from the jumps of section 13.4 and not from drift. The longer a
position is held the more rolls it meets.

### 13.7 The taker fee

The fee is in daily moves a lot. The least half spread is 0.25 of a daily move, so a
fee of 0.02 is 8% of it. A trader in this flow treats a fee as that much more distance
from fair value. Funding with the roll, one seed, 4 and 2, with the fund taking a fifth.

| Fee | Fills by uninformed traders | Fees taken | Of which to the fund |
| --- | --- | --- | --- |
| 0 | 3,043 | 0 | 0 |
| 0.01 | 2,848 | 51 | 10 |
| 0.02 | 2,660 | 94 | 19 |
| 0.05 | 2,199 | 193 | 39 |
| 0.1 | 1,608 | 283 | 57 |

- Each hundredth of a daily move costs about 6% of fills. That is the taste for
  distance the quoting rule assumes (`fill_decay` 6), not a measurement.
- A fifth of the fee does not fund the insurance fund. At 0.02 it brings 19 in ten days.
  Positions with no margin left cost 126 to 409 in the same ten days, and the half of
  each penalty that goes to the fund brought 23 to 98.

### 13.8 The house's pool

With no informed traders the house's pool had to hold at most 1,700 to 1,900 at 4 and
2, 3,300 to 4,000 at 8 and 4, and 6,300 to 6,900 at 16 and 8. Between 265 and 770 of
each is what it owed winning traders. The rest is margin on its own inventory, which grows
with the multiple. No order was refused for the pool and no winner was closed against
it, because the pool was set far above that.

With informed traders five minutes ahead of each price file, at 4 and 2, the house lost
12,022 in ten days, they made 12,316, and the pool had to hold 5,210. That is the loss
`docs/maker_tuning.md` is about, and the guard there is still off. A pool must be sized
for it until the guard is on.

The house's own result without informed traders ran from +465 to +1,068 across these
rows, and from -1,144 to +955 when the holding time changed. Ten days of one book is
too little to read anything from it.

### 13.9 What I would put in section 8

Each is a proposal. Ben sets them.

**Three changes first.** No multiple makes the short tenors safe while these stand.

1. **Apply funding with the roll.** The platform publishes the terms that roll a window
   and the funding for it together, and funding is not left to the clock. This changes
   section 4.8 and the `apply_funding` instruction, so it needed Ben's approval, which
   he gave (section 13.12). It is worth about two fifths of the margin lost at 4 and 2.
2. **Compute the roll from the forecast of the day that enters the window,** for the
   tenors the forecasts reach. This is in `wat/fair.py` and changes no rule here.
3. **Put a floor under the daily move that margins and the fee are made from,** so a
   market in a dry or out-of-season spell still posts margin for the weather coming
   back. The platform publishes amounts per lot, so this too changes no rule.

**Then, on what these ten days show:**

| Number | Section 8 proposed | I would propose | Why |
| --- | --- | --- | --- |
| `k_init`, `k_maint` from 2W out | 4 and 2 | 8 and 4 | With funding at the roll, no margin lost in these runs but one position. |
| `k_init`, `k_maint` at 1W | 4 and 2 | 12 and 6 | 0.6% at 8, none at 12. |
| `k_init`, `k_maint` at 3D | 4 and 2 | 16 and 8 | 0.3% at 12, none at 16. |
| 1D | 4 and 2 | not offered with margin until the roll is fixed | 0.3% to 0.4% still at 24 and 32. |
| Liquidation penalty | half a daily move | unchanged | It paid keepers 23 to 98 in ten days for 86 to 650 liquidations. |
| Least share closed, least size left | a fifth, a tenth of a lot | unchanged | A liquidation closed 65% to 80% of a position on average: the least share seldom decides. |
| Mark's largest move | 3 daily moves | 20, or a limit on time and not on size | Section 13.5. At 20 it held 9 updates in ten days. |
| Taker fee per lot | not proposed | 0.02 of a daily move | 8% of the least half spread, for about an eighth of fills in the assumed flow. |
| The fund's share of the fee | a fifth | all of it until the fund is at its target | Section 13.7. |
| The fund's first capital and target | not proposed | first capital no less than the worst day seen | 240 to 306 here, on about 300 positions opened a day. It grows with open interest and is not a fixed sum. |

The margins are per tenor. The program takes them as amounts per market and tenor, so
that needs no change to it.

### 13.10 What this does not show

- Ten days, in November, of one price history.
- The flow is assumed. A trader who adds margin, or who closes before a roll, would be
  liquidated less. One who holds through more rolls, more.
- One maker. With several, the mark is a median and a liquidation meets one maker's
  curve, not all of them.
- The skew charge of funding is left at nothing, as no parameter of it is set.
- A keeper who is slower than a second, or who is not there.
- What any of this is in money. That needs point values and real flow.

### 13.11 How it was run

```
cd maker && cargo build --release -p maker-cli
target/release/maker margins --dir CAPTURE/maker --inbox CAPTURE/events --seeds 2 \
  --collateral k_init=8,k_maint=4 --grid 'funding_with_roll=0,1' --out OUT/level_k8
target/release/maker margins --dir CAPTURE/maker --inbox CAPTURE/events \
  --collateral funding_with_roll=1 --grid 'exit_at_mark=0,1;mark_max_move=3,100'
target/release/maker margins --dir CAPTURE/maker --inbox CAPTURE/events \
  --collateral funding_with_roll=1 --grid 'cushion=1,1.5,2;hold_days=1,5'
target/release/maker margins --dir CAPTURE/maker --inbox CAPTURE/events \
  --collateral funding_with_roll=1,fund_target=100000 --grid 'fee=0,0.01,0.02,0.05,0.1'
target/release/maker margins --dir CAPTURE/maker --inbox CAPTURE/events --lead-secs 300 \
  --collateral funding_with_roll=1 --grid 'cushion=1'
target/release/maker margins --dir CAPTURE/maker --inbox CAPTURE/events \
  --collateral funding_with_roll=1 --grid 'mark_max_move=3,6,10,20'
```

The first was run for 4, 6, 8, 12 and 16 with both ways of funding, and for 24 and 32
with the roll. `CAPTURE` is the host's `/var/lib/whether-weather` (`maker/` and
`events/`). A run takes about three minutes a seed on one core. The script and every
run's full report are in `reports/collateral_sim/` on the Mac mini (`run.sh`,
`tables.py`, and a `margins.json` a grid).

### 13.12 What Ben decided from it, on 21 November 2026

| Question | Decision |
| --- | --- |
| When funding is added | With the roll. Section 4.8 is rewritten to it, the program does it in `publish_terms`, and `apply_funding` is gone. The simulator does the same unless a run asks for the rule as it was. |
| The taker fee | 0.02 of a daily move a lot "sounds reasonable". It is the number in section 8. |
| The 1D tenor | It is offered with margin. "I am happy with the 1D being the riskiest place to trade, this is where active traders should be mindful of their margin and occasional traders should be playing in longer duration tenors." |

So the row for 1D in section 13.9 does not stand: 1D is not held back. It still needs a
margin. Of those tried, 24 and 12 lost the least: 2 positions of 719 lost their whole
margin and 52 were liquidated at least once, with funding at the roll. At 32 and 16 it
was 3 and 48 of 729, so more margin than 24 bought nothing. I would start at 24 and 12.
It is three times what the tenors from two weeks out need.

Not decided: the margins for the other tenors, the fund's share of the fee, its first
capital and target, and the mark's largest move.

The two changes of section 13.9 that touch no rule here, a roll computed from the
forecast and a floor under the daily move, are in the pricing model and are being done
there.

## 14. Package 4: the member's account note

This is the design of the running commitment of section 7. Ben approved it on 22
November 2026, in answer to "Approve package 4's design (section 14) so I can start on the
circuits?": "Approve it". A change to it needs his approval, like any rule here. It rests
on a reading of Helius's pool at the release the ring pins (`cli-v0.10.0`), and section
14.9 says which parts of that reading have not been tried on a localnet. They are tried
first, before any circuit is finished.

### 14.1 What it has to do

A member must be able to prove to their auditor that a list of positions is all of
theirs, with nothing left out. Two things make that hard:

- A keeper liquidates a position without the member. So nothing that belongs to the
  member can be updated at that moment.
- Nothing a keeper sees may link two positions, so there can be no public value per
  member that a liquidation touches.

### 14.2 The idea

A member has exactly one **account note** in the ring. It holds their free balance and
the list of positions they have open.

- A position can only be opened by spending the account note and writing it again with
  the position added to the list. The trade's proof checks that.
- A position leaves the list only when the member shows that it has ended.

So the list can run behind: it may still hold a position a keeper closed an hour ago.
It can never be short. A proof over the list then says, for each entry, whether it is
still open, and that is checked against the pool's own trees.

### 14.3 The pieces

| Piece | What it is |
| --- | --- |
| A position's commitment, `K` | `Poseidon("WCMT", owner, close_key)`. `owner` is the member's owner hash in the pool and `close_key` is `Poseidon("WCLS", secret)`, as today. It replaces the two values `holder` and `closeKey` in a position's data. It is different for every position, because the secret is. |
| A position note | Owned by the ring's authority, as today. Its amount is its margin. Its data is `Poseidon("WPO2", maker, market, side, lots, entry, funding_entry, K)`. |
| The account note | A USDC note owned by the member. Its amount is the member's free balance. Its ring data is `Poseidon("WACC", list)`, where the list is 16 values, each a `K` or zero. |
| A settlement note | Owned by the ring's authority. Its amount is what the member is owed, which may be nothing. Its data is `Poseidon("WEND", K)`. Every ending the member did not sign leaves one. |
| The account register | One small account of the ring program per member, at `["member", tag]`, with `tag = Poseidon("WMEM", owner, nullifier secret)`. It is made when the account note is first made, and making it twice fails. |

Three choices in that table need a word.

- **The list is in the note's ring data, not its data.** The pool lets a ring fix the
  ring data of every note it moves, on every rail and in a merge. So a note with ring
  data can only come from one of the ring's own proofs, and every other proof of the ring
  pins it to zero, as the two circuits do today. The ring's merge and its deposit must
  set it to zero as well.
- **Sixteen places.** A member holds at most 16 open positions on one account. The number
  is a starting value. A larger list costs more in every proof that touches the account.
- **The tag needs the member's nullifier secret.** So only the member can work it out,
  and it says nothing to someone who knows their address. It is public once, when the
  account is made, and is never shown again.

The point value is not in a position's data. It is read from the market's terms by the
program each time and given to the proof, like the mark and the funding index.

### 14.4 What each instruction does to the notes

| Instruction | Notes in | Notes out | The member signs |
| --- | --- | --- | --- |
| Open an account | a plain note of the member | the account note with an empty list, and the register's account | yes |
| Fund | the account note, a plain note of the member | the account note with more in it and the same list | yes |
| Withdraw | the account note | the account note with less, a plain note of the member | yes |
| Trade | the account note | a position note, and the account note less the margin with `K` in an empty place | yes |
| Add or remove margin | the account note, the position note | both again, with the amount moved and the list unchanged | yes |
| Close | the account note, the position note | the account note with the payout added and `K` taken off the list | yes |
| Liquidate in part | the position note | a smaller position note with the same `K` | no: a keeper |
| Liquidate whole, or `reduce_maker` | the position note | a settlement note for `K` with what is left | no: a keeper |
| Claim | the account note, the settlement note | the account note with the amount added and `K` taken off the list | yes |

A member signs inside the pool's proof, on its anonymous rail, as for a trade today. The
ring's authority signs for the notes it owns in the same transaction. The profit or loss
of a close, a liquidation or `reduce_maker` is a public amount between the maker's pool
and the ring, as section 6 says.

The trade's proof also checks that `K` is not already on the list.

### 14.5 Why nothing can be left out

- A position note with a commitment `K` is made in two ways only: by a trade, which puts
  `K` on the member's list in the same transaction, or by a liquidation in part, which
  spends the note that held `K` before. So every position's `K` is on a list.
- There is one account note per member. The register allows one to be made, and every
  proof that spends an account note writes exactly one in its place.
- `K` leaves a list only in a close, which spends the position, or in a claim, which
  spends the settlement note for `K`. A settlement note for `K` is made only by spending
  the last position note that held `K`.
- A spent note cannot be shown as unspent: the pool's nullifier tree says so.

So for each `K` on the list exactly one of these holds, and each can be proven: an
unspent position note holds `K`, or an unspent settlement note for `K` exists.

### 14.6 The three proofs of section 7

Each is made by the member and checked by the auditor off the chain. Each takes a value
the auditor chooses, so a proof made for one auditor cannot be shown to another as fresh.

1. **This position is mine, and these are its terms.** The proof opens one position
   note: its terms are public, and `K` opens to the member's owner hash and a secret the
   prover knows. The note is in the pool's tree and unspent, at a root the auditor reads
   from the chain.
2. **This trade on chain was mine.** The same, and the position note is an output of the
   pool transaction whose hash the trade's instruction carried.
3. **These are all my positions.** The proof opens the member's account note, shows it
   is unspent, and for each of the 16 places shows it is empty, or holds a `K` with an
   unspent position note, whose terms are then public, or holds a `K` with an unspent
   settlement note. The auditor adds up whatever total they want from the terms.

The third proof shows the auditor every open position's terms. A version that shows only
a total is possible later and is not in this design.

### 14.7 What each party sees

- **The chain:** as section 6 says, and one thing more. When an account is made, a tag
  appears that nothing else can be matched to.
- **A keeper:** a position's terms and its `K`. Not the member, not their account, not
  their other positions.
- **The house and any maker:** the same as a keeper. Today the house reads the member's
  owner hash in every position it opens, and can see that two positions are one
  member's. With `K` it cannot.
- **Our ring service:** everything, while it makes the proofs, as today.

### 14.8 What this changes in section 6

1. **A member signs their own close.** Today anyone with the closing secret can close.
   Under this design a close also spends the account note, so it carries the member's
   signature. The ring service can then no longer close for a member with the secret
   alone.
2. **A member opens an account once** before a first trade, and trades from the account
   note, not from any note they hold. Three instructions come with that which section 6
   does not list: open an account, fund and withdraw.
3. **At most 16 open positions** on one account.
4. **Every ending a keeper makes leaves a settlement note,** also when nothing is left
   for the member, so that the member can take the position off their list.
5. **The point value is not written into a position.**

### 14.9 What is read and not yet tried

From Helius's source at the pinned release, and to be tried on a localnet before any
circuit is finished:

- One pool transaction may spend a note of a member and a note of the ring's authority
  together, on the anonymous rail, with two notes in and two out.
- The ring data of a note is free for the ring to set and is carried through such a
  transaction.
- Helius's circuit library has one check for "this note is in the tree and unspent",
  which the three proofs of section 14.6 use.
- Whether a merge can take an account note is not known. If it can, a member could
  destroy their own account note. They could then prove nothing and open no second
  account, so no false proof comes of it, but the ring should refuse it if it can.

One thing was found for package 5 and is not decided here. A close pays its profit from
the maker's pool, which is a token account of the perps program. The pool takes tokens
only from an account whose owner signs. So the perps program has to pay the profit to
the ring before the ring forwards the transaction, and its ring entry point moves money
after all. That changes a sentence of section 12 and is for Ben to approve with
package 5.

### 14.10 Limits

- **It is per shielded key, not per person.** Someone with two keys has two accounts,
  and each proof speaks for one. Nothing on a chain can prevent that.
- **The list runs behind** until the member claims. A proof made in between shows the
  ended position as ended, so the auditor is not misled.
- **A proof says what was true at the roots it names.** A spend in the last moments
  before those roots may not be in them. The auditor chooses how old a root they accept.
- **Ben runs the setup of every circuit,** as for the two today. Whoever holds a setup's
  randomness can forge that circuit's proofs.

## 15. Package 5, as built so far

Package 5 is the ring on these rules. It is built in steps, each tested on a localnet, on
`claude/ring-collateral`. The ring that goes to devnet first is unchanged on `claude/devnet`.
Nothing here is deployed. Sections 15.1 to 15.13 are written as each step stood when it was
built, with the first ring still beside it. Section 15.14 removes the first ring.

### 15.1 Built: the account note

Three instructions of the nine in section 14.4, with a circuit each: Open, Fund and
Withdraw. None of them touches a position or the perps program.

| | Constraints | Compute units | Transaction |
| --- | --- | --- | --- |
| Open | 3,040 | 311,227 | 1,194 bytes |
| Fund | 3,406 | 306,247 | 1,193 bytes |
| Withdraw into a plain note | 3,412 | 304,335 | 1,316 bytes |
| Withdraw out of the pool | the same circuit | 307,124 | 1,302 bytes |

The compute and the sizes are of one run on a localnet (`rings/build/account.json`). Most of
the compute is the pool's own proof.

What the tests hold it to (`rings/test/tests/account_circuits.rs` with no chain,
`rings/test/tests/account.rs` on a localnet):

- A member's tag is the same every time, and no other member has it. A proof does not
  verify under another tag.
- A second account for the same member is refused, with a sound proof, because the tag is
  registered.
- An account starts with an empty list. Funding and withdrawing change neither its member
  nor its list.
- An account note cannot be the note an account is opened from, the note added in a Fund,
  or the note a Withdraw pays. Each would leave a member with two accounts, or drop a list.
- A deposit that names ring data is refused.
- A proof of one instruction does not verify under another.

### 15.2 What the first trial found of section 14.9

- **Ring data is carried.** The pool keeps a note's ring data through a transaction, and each
  account note was spent by the next step under its hash with its list.
- **Two notes of one member go in together** on the anonymous rail. A note of a member and a
  note of the ring's authority together is not tried yet: no instruction built so far needs
  it. Close and Claim do.
- **A merge cannot take an account note:** the ring program forwards no merge.
- **Two openings were found that section 14.3 did not name,** and both come from the same
  fact: the pool writes into a ring's note whatever ring data the transaction's maker gives.
  1. A deposit into the ring names its notes' ring data. The ring forwarded deposits as
     they came. It now refuses one that names any.
  2. Transfer forwards a member's own transaction with no proof of the ring's. So a member
     can write themselves a note with ring data through it. Transfer is still there,
     because the venue and the wallet of the first ring enter, merge and leave through it.
     It goes when they trade from account notes. Until then an account note can be forged
     on this branch. It is gone since section 15.14.

### 15.3 Built: a position opened from the account note

`OpenPosition`, with its circuit (6,520 constraints,
`rings/prover/circuits/account/position.go`). It calls the perps program's `TradeRing` of
section 16.

- The account note goes in. The position and the account note come out. The position holds
  the initial margin of the market's terms and is the authority's. The account note's list
  has the position's commitment in a place that was empty.
- The circuit refuses a commitment that is on the list already, a place that is taken, a
  list that loses another position, a commitment of another member, and a margin below
  what the terms ask.
- The taker fee leaves the pool to the till in the same transaction. The perps program
  takes it from there, and the till must end as it began. So a transaction that pays the
  till more than the fee is refused, and one that pays less fails.
- The program reads the maker, the market, the funding index, the margin per lot and the
  fee from the perps program's own accounts, and checks the proof against them before
  anything moves.

On a localnet it took 348,786 compute units and 1,819 bytes (`rings/build/position.json`,
`rings/test/tests/position.rs`). A second position opened from the account note the first
one left, into the next place of the list.

### 15.4 Built: a position closed into the account note

`ClosePosition`, with its circuit (6,718 constraints). It calls the perps program's
`CloseRing` of section 16.

- The account note and the position go in. The account note comes out, holding what the
  rules pay the member less the fee, with the position off its list.
- Only the member can make the proof. The position's commitment is of the account's own
  owner and of a close key whose secret the prover knows, and it sits in the place of the
  list that is emptied. The member's key also signs the pool's transaction. So section
  14.8, point 1, holds as built: the ring service cannot close for a member.
- The circuit refuses a secret that does not open the position, another member's position,
  a place that does not hold it, a list that loses another position or keeps this one, and
  a margin or an entry that is not the note's.
- The circuit says nothing of what the close pays. The instruction names the position in
  the clear, the program and the perps program each run the rules on it, what they worked
  out must agree, and the till must end as it began. The pool's own proof conserves USDC,
  so the account note can hold no other amount.
- The order is section 16.2's. A profit: the perps program pays the till, then the pool's
  transaction takes it in. A loss: the pool's transaction pays the till, then the perps
  program takes it.

On a localnet (`rings/test/tests/position.rs`, `rings/build/position.json`):

| | Compute units | Transaction |
| --- | --- | --- |
| Open a position | 348,864 | 1,819 bytes |
| Close at a profit | 358,086 | 1,685 bytes |
| Close at a loss | 358,358 | 1,717 bytes |

A long and a short were opened, the maker's price rose, and both were closed: the long at
a profit and the short at a loss. After them the list was empty, the maker's market was
flat and its pool owed nothing. A close sent with another limit than its transaction was
made for did not land.

This was the trial of the last points of sections 14.9 and 16.6. One pool transaction
spends a member's note and the authority's note together on the anonymous rail, and
carries a public deposit from the till or a public withdrawal to it.

### 15.5 Built: margin added and taken out

`AdjustMargin`, with its circuit (5,911 constraints). It calls nothing: no money leaves the
ring.

- The account note and the position go in, and both come out. The position keeps its data,
  so its commitment, its entry and its funding index, and holds the new margin. The account
  note keeps its list. The pool's own proof makes what one gains the other's loss.
- Only the member can make the proof, as for a close.
- The instruction names the position and both margins in the clear. The program holds the
  change to section 4.2 with the rules' own function, at the market's terms and mark:
  margin is added at any time, and taken out only while what stays is at least the initial
  margin and the position's equity at the mark is too. A market with no mark lets nothing
  out.

On a localnet, in the same run as section 15.4: 5 USDC added to the long (319,689 compute
units, 1,526 bytes) and 3 of it taken out again (318,918). Taking margin out to one unit
below the initial margin was refused.

### 15.6 Built: a keeper's liquidation, and the member's claim

`Liquidate` and `Claim`, with three circuits: one for a part liquidated (3,849
constraints), one for a whole position ended (3,426) and one for the claim (6,371).
`Liquidate` calls the perps program's `LiquidateRing`.

- **Any keeper liquidates, and the member has no part in it.** A position is the
  authority's note, so whoever can open it can prove its spend. The keeper reads its terms
  and its commitment and learns nothing of the member.
- **A part closed:** the position goes in and comes out smaller, with the same commitment
  and entry, its funding settled, and what is left of its margin. The member still closes
  it with the same secret.
- **The whole closed:** a settlement note comes out for the same commitment, holding what
  the member is left. It is written also when that is nothing.
- **The rules decide, not the circuits.** The instruction names the position in the clear.
  The program and the perps program each work out what section 4.5 does to it at the mark,
  refuse a position that is not below its maintenance margin, and must agree. The loss and
  the penalty leave the pool for the till, and the till must end as it began.
- **The claim is the member's alone.** The settlement note's commitment is of the account's
  own owner and of a close key whose secret the prover knows. The account note takes what
  the settlement note held and lets go of the position.
- The circuits refuse what is left written under another commitment, at another entry or
  with another margin, a settlement note for another commitment or another amount, another
  member's settlement note, and a claim that leaves the position on the list.

On a localnet, in the same run as sections 15.4 and 15.5:

| | Compute units | Transaction |
| --- | --- | --- |
| Liquidate a part | 292,734 | 1,574 bytes |
| Liquidate the whole | 289,777 | 1,574 bytes |
| Claim | 311,634 | 1,226 bytes |

A long of three lots was liquidated as the mark fell by five at a time: in part, and then
whole, with the loss going to the maker's pool and the penalty to the keeper and the
insurance fund each time. The member claimed what was left. A second position, of one lot,
was lost beyond its margin in one fall and liquidated whole: its settlement note held
nothing, and the member claimed it all the same, which emptied their list. So a note of
the authority's may hold nothing, which section 14.3 needs and had not been tried.

### 15.7 Built: a winner closed against a short pool

`Reduce`, which calls the perps program's `ReduceRing`. It needs no circuit of its own: it
uses the one for a whole position ended (section 15.6).

- **Any keeper sends it, while the maker's pool is below its floor** (section 4.7). The
  member has no part in it and the keeper learns nothing of them. The keeper is paid
  nothing, and no fee is charged.
- **The position closes whole at the mark** and its maker takes the other side. The
  position goes in and a settlement note comes out for the same commitment. It holds the
  member's margin, whole, and what the rule pays: their profit in full while the pool and
  the insurance fund hold what the maker owes in all, and the same share as every winner
  when they do not.
- **The rule decides, not the circuit.** The instruction names the position in the clear.
  The program reads the maker's floor and what it owes from the perps program's account,
  works out what the rule pays, and holds the proof and the perps program to it. A pool at
  or above its floor, and a position that is not winning, are refused.
- **The money comes in through the till.** The perps program pays the till from the maker's
  pool and then from the insurance fund, the pool's transaction takes it in, and the till
  must end as it began.
- The member claims the settlement note as after a liquidation.

On a localnet:

| | Compute units | Transaction |
| --- | --- | --- |
| A winner paid in full | 282,026 | 1,509 bytes |
| A winner paid a share | 283,408 | 1,509 bytes |

A long of three lots was opened and its maker took out of its pool all but what it must
hold. While the pool covered the position, closing it this way was refused. The mark rose by
five, the pool fell below its floor, and a keeper closed the position: the profit left the
maker's pool for the member's settlement note, nothing else moved, and the member claimed
the note. A settlement note written for one unit more than the rule pays was refused. Then
the same again with a rise of twelve, which the pool could not pay: the pool and the
insurance fund paid all they held, part of the profit stayed unpaid, and the member's margin
came back whole.

### 15.8 Built: a member's wallet on account notes

`AccountWallet`, in `rings/wallet`, beside the first ring's wallet, which the venue still
uses. It reads no chain. It builds each request, signs it on the member's device, and takes
the venue's answer.

- **One request at a time.** Every request spends the account note and writes it again, so
  a second cannot be made until the first is answered.
- **The first grant makes the account, and each later one is added to it.** A grant is a
  plain note of the ring, as the faucet gives one today.
- **The amounts are not sent.** The wallet and the venue each work them out from the
  quote's terms with the rules' own functions, which are the ones the ring program runs. A
  quote now carries the market's terms: the point value, the margins, the fee and the
  funding index. The venue signs all of them.
- **The member signs everything,** a close and a claim too, as section 14.8 says. The venue
  is still sent a position's closing secret, because it makes the ring's proof. The secret
  alone closes nothing.
- **A request has landed when the account note it writes is in the pool's tree,** whatever
  was heard of its send. The request's id is that note's hash.
- **What a keeper did is learned from the venue.** The wallet is told that a position is
  smaller, or that it has ended and what its settlement note holds. It then claims.
- Left out: withdrawing from the account. The ring program has it (section 15.1), and the
  wallet does not ask for it yet.

The tests hold it to this with no chain (`rings/wallet/tests/account.rs`). And each kind of
request is rebuilt as the venue will rebuild it and proved with the ring's circuits from
what the request carries alone: an account opened and funded, two positions opened, margin
added and taken out, a close at a profit and one at a loss, and a claim
(`rings/test/tests/wallet_circuits.rs`). The pool's own proof of a request is not made
there. That is tried with the ring service, on a localnet.

### 15.9 One thing found that section 14 does not settle

A keeper writes a note the member needs later: the smaller position after a partial
liquidation, or the settlement note. To spend it the member must know its blinding, which
the keeper chose. Our keeper encrypts it to the venue, and the venue tells the wallet. A
keeper that is not ours need not tell anyone. The member could then neither close what is
left of the position nor claim what they are owed.

On a test instance whose only keeper is the venue's this does not arise. Before any other
keeper is let in, the circuits for a keeper's two instructions should fix the blinding to a
value anyone can work out from the position, so that no one can withhold it. That is a
change to section 14 and to two circuits, and it is for Ben to approve.

### 15.10 Next, in order

1. The ring service on account notes, against the perps program with collateral: the quote,
   the faucet, and a deposit, a trade, a close, a change of margin and a claim, each recorded
   before it is sent. Tried on a localnet with the wallet of section 15.8. Built: section
   15.11.
2. A keeper for the ring's positions, and the service telling a wallet what a keeper left.
   Built: section 15.12.
3. The ring's set-up beside the perps program with collateral: the ring registered with it
   and its till made, and the program that serves the ring. Built: section 15.13.
4. Transfer, the first Trade and Close, `SetTerms`, the house pool's notes, their two
   circuits and the first wallet removed. With them go the first ring's service, its link
   to the chain and its set-up of the first perps program, because `program/services`
   already does both for this program. They stay until then because the first ring's
   localnet run stands on them. Built: section 15.14, which also says what else had to go
   with them.
5. The wallet in the browser and the page. Built: section 15.15. Then the listing for
   devnet, the deploy scripts, the unit files and the runbook. Built: section 15.16. The
   listing itself is written when the publisher has run on devnet.
6. Package 6: the three proofs of section 14.6.

### 15.11 Built: the ring service on account notes

Step 1 of section 15.10. It is `rings/venue/src/accounts`, beside the first ring's service,
which the devnet instance still uses and which is unchanged.

- **It runs against the perps program with collateral.** It has no set-up and no link to
  the chain of its own. A quote reads the market's terms and the maker's curve from the
  chain, and prices the size with the program's own fill rule.
- **A quote carries the market's terms,** and the venue's mark covers every one of them.
  Before it proves a trade or a close, the service reads the terms from the chain again.
  If they changed since the quote, it refuses, because the ring program would.
- **One call takes every kind of request:** an account opened or added to, a trade, a
  close, a change of margin and a claim. The service rebuilds the transaction from what
  the request carries, checks the member's signature against it, makes the pool's proof
  and the ring's proof, and sends it as the relayer.
- **Every request is written down before it is sent.** A request with no record was never
  sent. One with a record and no answer may be on chain, and the pool's tree says which:
  it has landed when the account note it writes is there.
- **The faucet** shields test USDC into the ring as a plain note of the member's, as the
  first ring's does. There is no house pool of notes to fund: a profit is paid from the
  maker's pool in the perps program, through the till.
- **A market with no taker fee is not quoted.** The ring's instruction for a trade always
  carries the fee's payment to the till.

Left out, and where each belongs:

- The program that serves it, and the file that says where an instance is on chain. Both
  are built since: section 15.13.
- The price a trade filled at. The answer names the member's limit, which is the price
  they trade at. The fill is in the transaction's log, for the page of step 5.
- A withdrawal from the account, as in section 15.8.

It is tried on a localnet with the wallet of section 15.8, the perps program with
collateral, the ring program and Helius's pool, indexer and prover
(`rings/test/tests/account_venue.rs`). A wallet with nothing but a seed:

1. takes test USDC and opens its account;
2. goes long three lots on a quote, and the fee reaches the insurance fund and the
   treasury;
3. adds margin and takes it out again;
4. is refused a close on a quote from before the maker's price moved, and keeps the
   position;
5. closes at a profit, which the maker's pool pays;
6. opens a short and closes it at a loss, which the account pays;
7. has a position liquidated in parts and then ended, is told so, and claims what was
   left;
8. has a winner closed against a short pool, and claims its margin and its profit.

The service's own keeper does the liquidating (section 15.12).

The same run holds the service to its records. Started again on the same journal, it
answers for what it sent. With a record of a request and no answer, it finds the request
in the tree. With a record of a request it never sent, it answers that the request is
pending until the deadline is well past, sends no second copy, and then answers that it did
not land.

It refuses a second grant inside the faucet's wait, a request changed after it was signed,
terms the venue did not quote, and margin taken out below the initial margin.

### 15.12 Built: the ring's keeper

Step 2 of section 15.10. It is `rings/venue/src/accounts/keeper.rs`.

- **The service keeps a book of the ring's open positions.** Every transaction's record in
  the journal says what it does to the book if it lands: a position's note written or
  written again, a position closed, a position ended with what is left for its member, or
  that claimed. The book holds each note's opening and no secret of a member's.
- **One pass of the keeper goes over the book.** For each position it asks the rules' own
  functions, at the mark the chain holds: is it below its maintenance margin, or is it
  winning against a maker whose pool is below its floor? If so it liquidates it
  (section 4.5) or closes it against the pool (section 4.7). A position that cannot be
  acted on now is left for the next pass.
- **What the keeper writes is recorded before it is sent.** The note it writes is one the
  member needs later: the smaller position, or the settlement note. Its opening is in the
  journal before the transaction goes out.
- **A wallet asks what became of its positions** (`POST ring/positions`) and is told: the
  position is smaller, or it has ended and what its settlement note holds. It asks with
  the close key that opens the position's commitment. Only the member's wallet and the
  venue hold that key, so no one else is told a note's opening.

Three things it leaves, stated once:

- **The book is the journal's.** A venue that loses its journal no longer knows the ring's
  positions and cannot keep them. The notes are encrypted to the venue's key, so they could
  be read back from the chain. That is not built. It is built since: section 15.18.
- **Nothing called the keeper on a timer** when this was built. The program that serves
  the ring now does, when it is told to (section 15.13).
- **The relayer's key pays for the keeper's transactions, and the keeper's half of a
  penalty goes to the relayer's token account.** Ben allowed the relayer's key on the host
  for members' trades. Whether it may also pay for the keeper, or a key of the keeper's
  own does, is his to say before the host runs it. He has said: the relayer's (section
  15.16). Nothing here needs a member's key or the house's.

Section 15.9 stands as written. This keeper tells the venue what it writes because it is
the venue. A keeper that is not ours still need not.

One fault of the venue's was found and mended on the way. To ask whether a note is in the
pool's tree, the venue used a call of Helius's client that waits up to a minute for the
note to appear. So every request the service refused, and every question about a request
that had not landed, took a minute to answer. It now asks once and answers with what the
indexer holds. The first ring's service used the same call and is quicker by the same
change: its localnet run went from about four minutes to about ten seconds.

It is tried in the same localnet run as section 15.11. The keeper leaves a healthy
position alone. As the mark falls it liquidates a long in parts and then ends it, and its
half of each penalty reaches the relayer. It leaves a winner alone while the maker's pool
covers it, and closes it once the pool is below its floor. Each time the wallet asks, is
told, and claims. The service refuses a question about a position from an asker who does
not hold its close key.

### 15.13 Built: the ring's set-up, and the program that serves the ring

Step 3 of section 15.10. It is `rings/venue/src/accounts/setup.rs` and two programs,
`whether-ring-setup` and `whether-ring-venue`.

**The set-up comes after the perps program's own.** `perps-setup` names the platform and
the mint and admits the maker, and the platform's publisher lists the markets. The ring's
set-up refuses to start until the program is initialized and the maker is admitted, and
says which of those is missing. Then it does five things, each only if the chain does not
show it done:

1. the pool takes the perps program's mint;
2. the ring is registered with the pool, for this perps program and this mint;
3. the ring's till is made: the token account of the ring's authority;
4. the platform lets the ring's authority trade for members;
5. the relayer gets a token account, and test USDC in it if the deployer may mint.

Two keys sign, and Ben holds both: the deployer, which is the ring program's upgrade
authority and pays for the accounts, and the platform, for step 4 alone. Each step is shown
before it is sent and waits for a typed yes. When all are done the tool writes the file
that says where the instance is on chain. A second run sends nothing.

Three things in it are choices:

- **Step 4 replaces another ring.** The perps program takes one ring. If another address is
  registered, the step says so before it is approved, and that address can no longer trade
  for members once it is sent.
- **Step 5 does not fail where the deployer may not mint.** It makes the token account,
  says who may mint, and the tool says at the end that the faucet has nothing to give.
- **The listing repeats each market's number, and the platform's registry is the source of
  them.** The chain does not hold a market's name. A listing with another market's number
  would quote that market under this one's name. So `status` and the program that serves
  the ring take the publisher's registry file and refuse a listing that disagrees with it.
  On a host the program is started with that file. The listing for devnet is written from
  the registry once the publisher has run there, in step 5.

**The program that serves the ring** is `whether-ring-venue`. It reads the listing, the
instance file, the relayer's key and the venue's seed. Before it listens it checks that
the chain holds the instance as the set-up leaves it, and answers for any request its
journal holds with no answer. Then it serves the calls of section 15.11.

**The keeper runs only when the program is told to run it,** with `--keeper-seconds`: one
pass over the book, a wait, and again, for as long as the program runs. A pass that fails
is reported and the next one tries again. Without that option the program says at its
start that no position is liquidated. That is so because whether the relayer's key may pay
for the keeper on the host was Ben's to say (section 15.12; he has said, section 15.16),
and the unit file of step 5
will hold his answer. `health` says whether a keeper runs, when it last finished a pass,
and whether it is late.

It is tried in the same localnet run as sections 15.11 and 15.12, which now starts from the
set-up's own code and not from instructions written into the test:

- The set-up refuses a maker that is not admitted, a platform that is not the program's and
  a key that is not the deployer's. Declined, it sends nothing. Approved, it sends the five
  steps in order and names the instance. Run again, it sends nothing.
- `whether-ring-setup`, as its own process, finds every step done and writes the same file,
  and its `status` reads the chain.
- `whether-ring-venue`, as its own process on that file and on the journal the run had
  kept, refuses to start on a listing whose numbers are not the registry's. Started on the
  right one, it takes a trade from the wallet over HTTP. Then the mark falls, and its own
  keeper, on its timer, liquidates the position and the wallet is told.

Not built here, and where each belongs: the listing for devnet, the unit files and the
runbook (step 5). The service still does not read its book back from the chain after a
lost journal (section 15.12).

### 15.14 Built: the first ring removed

Step 4 of section 15.10. The first ring ran a minimal rule of its own, on plain notes,
against the first perps program. It is removed from `claude/ring-collateral`. It stands
as it was on `claude/devnet` and `claude/perps-ring`, and `docs/privacy_rings.md`
describes it.

**What it closes.** Section 15.2 found that Transfer forwarded a member's own transaction
with no proof of the ring's, so a member could write themselves a second account note.
The ring program now forwards no transaction of the pool's without a proof of its own.
A member comes in by a deposit, which gives a plain note, and leaves by Withdraw, which
pays a token account outside the pool.

**What is gone from `rings/`:**

- From the ring program: `SetTerms`, Transfer, the first Trade and Close, the terms
  account, and what it read of the first perps program. Their numbers are not used again:
  instructions 1, 3, 4 and 5, errors 604 and 605, and account kind 2.
- Two circuits, `trade` and `close`. Nine are left, and none of the nine changed: the
  committed verifying keys are the same files.
- From the client side: the first ring's position note and its payout, its witnesses and
  instructions, and the first perps program as a client calls it. The ring's workspace no
  longer builds `program/solana`, which is itself unchanged.
- The first wallet, with its bindings for a browser and the script a page loaded.
- From what the house runs: the first service with its quotes and its journal, the maker's
  link to the chain (`whether-chain-link`), and the set-up of the first perps program
  (`whether-devnet`). One thing of that tool is kept: `whether-ring-setup ids` now writes
  the address file of a devnet build.
- The first ring's own tests: its circuits, and its two localnet runs.

**What went with it that step 4 did not name.** These build, install or feed programs
that are no longer on the branch, so they could not stay as they were:

- `deploy/devnet`: the first ring's unit files, and the scripts that build and install it.
- `docs/devnet.md`: Ben's runbook for the first ring's instance.
- `rings/deployments/devnet/listing.json`: the first ring's listing, in its own form.
- `wat devnet-prices`: the pricing step that wrote the listed part of the price file for
  the first ring's maker. The maker of the perps program with collateral reads the whole
  price file.

All four are on `claude/devnet`. Step 5 builds their like for the ring on account notes.

**One thing changed for what stays.** A wallet's instance must name the till. It was
optional while one of the two rings had none. The calls of section 15.11 are as they
were, and nothing else a wallet sends or is sent changed.

**What was tried:**

- The ring program refuses each of the four removed instructions, and still takes each of
  its own (`rings/program/src/lib.rs`).
- On a localnet, a member builds the transaction that Transfer would have forwarded: a
  plain note of theirs in, and a note with an account's ring data out. The pool's own
  proof of it is sound. Sent under each of the four old numbers, the program refuses it,
  and the plain note is still there for the Fund that follows
  (`rings/test/tests/account.rs`).
- The whole suite, with no part of the first ring: 64 host tests, 9 of the circuits and
  of a wallet's requests against them, and the three localnet runs of sections 15.1 to
  15.13. The nine circuits have the sizes they had.
- The devnet build, which reads its nine verifying keys from files Ben's setup makes. It
  was built once from a made-up address and a throwaway setup, which were deleted. With a
  key missing, the build names it. With test keys in their place, it refuses.

**What it leaves:**

- The branch has no wallet for a browser, no instance to deploy and no runbook. The
  screen at `site/devnet/` is still written for the first wallet. All of that is step 5.
  The wallet and the screen are built since: section 15.15.
- A member cannot pay another member inside the ring, and cannot join two plain notes
  into one. Fund takes one plain note at a time. Nothing built here needs either.
- The decision of section 15.9 is still Ben's, and so is which key pays for the keeper on
  the host (section 15.12). The second is decided since: section 15.16.

### 15.15 Built: the wallet in a browser, and the screen

The first half of step 5 of section 15.10.

**The wallet in a browser** is the wallet of section 15.8, built to WebAssembly
(`rings/wallet/src/browser.rs`), and the script a page loads
(`rings/wallet/browser/ring-wallet.js`). The script keeps the saved wallet in the browser's
storage, makes the calls of section 15.11, and signs every request on the device. The seed
and the signing key do not leave it. `whether-ring-venue --wallet-dir` serves the build.

Four things in it are choices:

- **A page is shown no secret.** What the wallet hands a page of a position is its terms,
  its state, what a close paid or a keeper left, and what the member may do with it now.
  A position's closing secret and its note's blinding are not in it
  (`rings/wallet/src/view.rs`, which is the same code in both builds).
- **Test USDC goes into the account by a request of its own.** The faucet's grant is a
  plain note. It waits until the pool's tree shows it, and then the member puts it into
  their account: the first time that opens the account. The screen offers that step and
  does not take it for the member, because it is a request the member signs.
- **Time is the chain's.** Every deadline is checked against the chain's clock, and a
  device's clock need not agree with it. The script reads the chain's clock from the
  service's `health`, keeps the difference, and reads it again each minute. A request that
  names no quote runs out three minutes on by that clock. The screen counts a quote down
  by it. This was found on the localnet, whose clock the test had moved three and a half
  minutes ahead: by the device's clock a deposit, a change of margin and a claim would
  each have been refused as run out, and every countdown would have been wrong.
- **The wallet asks after its positions.** A member has no part in a liquidation, so
  `refresh` asks the service what became of each open position, with the key that opens
  it, and the screen does so every ten seconds while one is open.

**The screen** is `site/devnet/`, written again for accounts: test USDC and the account, a
quote with the margin, the fee and the margin to stay open, a trade, a change of margin, a
close with what it would move into the account, and a claim of what a keeper left. It
works out no amount. Every figure is the quote's, the service's answer's or the wallet's,
and a test holds its script to doing no arithmetic. It no longer reads the maker's
`venue.json`. The main page links the screen only while the ring service answers
`ring/info`.

**What was tried:**

- The two builds against one fixture. The native build writes what it derives and shows
  from a seed, a grant and two quotes, and the browser's build, under Node with a stand-in
  venue, must give the same: the address, the nullifier secret, a position's close key and
  commitment, the amounts, and what a page is shown (15 tests,
  `rings/wallet/browser/test/`).
- In those tests: a request is saved before it is sent, one that was not sent is undone,
  one with no answer stays in flight until the tree shows its note or its deadline is well
  past, what a keeper left is told and claimed, and deadlines follow the chain's clock.
- The screen in a browser, against `whether-ring-venue` on a localnet, served with the
  headers the host's nginx sends (`rings/run-demo.sh`). With a wallet made in the page:
  test USDC arrived and waited, the account was opened with it, a long of one lot was
  quoted and opened, its margin was raised from 8 to 12, the mark was moved down ten
  points and the service's keeper liquidated it, the screen showed it as ended with
  0.696685 left and that was claimed, and a second long was closed three points up for a
  profit of 2.377069 after the fee. The wallet came back from the browser's storage after
  a reload with its position.

**What is not built or not tried:**

- Withdrawing from the account in the wallet, as in section 15.8.
- The listing for devnet, the unit files, the scripts that install them and the runbook.
  They are built since: section 15.16.
- The screen on devnet, or behind the host's nginx. The localnet run had one market, and
  no `markets.json`, so a market showed by its id and not by its place's name.
- Two browsers at once, and a browser other than the one the run used.

### 15.16 Built: the ring's instance for devnet, and the keeper's key

The second half of step 5 of section 15.10. Nothing of it has run on the host or on
devnet. Each step that makes a key, signs or deploys is Ben's, and
`docs/ring_devnet.md` is the order of them.

**The keeper's key is decided.** On 23 November 2026, asked "Which key pays for the
keeper's transactions on the host?", Ben answered "The relayer's". So the ring service on
the host runs its keeper, every ten seconds, and holds one key. The relayer's key pays for
members' transactions and the keeper's, and takes the keeper's half of a penalty, which
lands in the same token account the faucet gives from.

**The listing is written from the publisher's registry.** `whether-ring-setup listing`
takes the registry file, the markets and the tenors, and writes the listing with the
registry's numbers and days. It refuses a market or a tenor the publisher has not listed,
and it does not write over a listing that is there. So the listing and the registry cannot
disagree when it is written, and the ring service holds the two together again each time
it starts. The listing for devnet cannot be written yet: the registry exists only once the
publisher has run there.

**The instance on the host** is `deploy/ring`, beside the perps services and apart from
them: its own releases under `/opt/whether-weather/ring`, its own state, its own folder of
Ben's files, two units and one nginx snippet.

- `whether-weather-ring-venue` is `whether-ring-venue` with its keeper. It is handed the
  relayer's key and the venue's seed as credentials and sees no other key on the host. It
  does not start until those, its settings and the publisher's registry are there.
- `whether-weather-ring-prover` is Helius's prover server, installed by the hash its
  release gives.
- The ring's programs are built for the host in a container, because they carry the
  prover's bridge, which is Go and C. The perps services are cross-compiled and could not
  be built that way.
- The ring's relayer is a key of the ring's own, not the perps screen's relayer. That is a
  choice of this build and not a decision of Ben's: each service is handed only its own
  key, and the two would otherwise share one stock of test tokens.

**What was tried:**

- The listing written from a registry, on a localnet, by the tool as its own process: it
  is the listing the run was set up on, it is not written over, and from another registry
  it carries that registry's number, which the ring service refuses to start on.
- The container build, on the Mac mini, for a localnet. Both programs came out as Linux
  x86-64 and ran their `help` in an x86-64 Ubuntu 24.04 container, which is what the host
  is.
- The units and the scripts against the programs' own sources
  (`tests/test_deploy_ring.py`): each option a unit gives is one the program takes, the key
  and the seed reach the service only as credentials, the deploy ships what the install
  asks for, and the install touches nothing of the demo's or of the perps services'.

**What was not tried:** no unit has been loaded by systemd, no script has run on the host,
nginx has not been given the snippet, the devnet build of the host's programs has not been
made, and the pool's indexer on devnet has not been reached. `docs/ring_devnet.md`,
section 14, has the whole list.

**What is left of package 5:** withdrawing from the account in the wallet, and the service
reading its book of positions back from the chain after a lost journal (section 15.12).
Then package 6. The first is built since: section 15.17.

### 15.17 Built: test USDC taken out of the account

The ring program has had Withdraw since section 15.1. The wallet, the service and the
screen now build it, so a member can leave.

- **The member names an address, and its token account is paid.** The request carries the
  amount and the address. The member's signature covers both, through the pool's own
  transaction, so whoever relays the request can change neither.
- **Only the free balance can be taken.** A position keeps its margin until it is closed.
- **It is public, and the screen says so where one is made.** The chain shows the amount
  and the address that is paid. It does not show whose account the amount left. An amount
  and a time can still give a member away, as section 6 says of every public amount.
- **The service makes the token account if the address has none,** in the same
  transaction, and the relayer pays its rent, about 0.002 SOL. It already pays the rent of
  each member's place in the register. Both are costs of the relayer that anyone with a
  wallet can cause, and the limit on them is the site's own limit on requests.
- **A withdrawal does not pay the ring's own till.** The wallet refuses to build one.

Tried: with no chain, that the wallet refuses more than is free, an amount of nothing and
an address that is none, and that a request changed after signing is refused
(`rings/wallet/tests/account.rs`); the ring's proof made from what the request carries
(`rings/test/tests/wallet_circuits.rs`); the browser's build; and on a localnet, through
the service, 10 test USDC taken out to a fresh address with no token account, which then
held 10. The transaction named the address and no key of the member's, and the same
request with another address in it was refused.

Not tried: the screen's form in a browser.

### 15.18 Built: the book read back from the chain, and a gap it showed

The last piece of package 5. A service that starts with no journal reads its book of
positions back from the pool's record of the ring, so a lost journal no longer leaves
positions that no keeper knows of.

- **A position's note carries its own opening.** Beside its amount and its blinding, the
  note's ciphertext now holds what its data hash commits to: the maker, the market, the
  tenor, the side, the size, the entry, the funding index and the commitment. A settlement
  note carries the commitment it is for. The ciphertext is for the venue's key, as before,
  and is about 100 bytes longer for a position. The pool's commitment does not bind those
  bytes, so whoever reads them hashes them and compares: an opening that does not give the
  note's own hash is passed over.
- **The service reads the ring's whole record when its journal is empty.** It asks the
  pool's indexer for every transaction of the ring, opens the notes that are for its key,
  and books the unspent ones: the open positions, and what keepers left that no member has
  claimed. It reads the whole record or it does not start. It writes what it found into
  the new journal and goes on from there.
- **The service checks the opening of every position it is asked to prove.** The member's
  wallet makes the note's ciphertext. Before the service proves a trade or a change of
  margin, it opens the position's note with its own key and refuses the request if the
  opening is missing or is another position's.
- **What a lost journal still loses:** who was given test USDC and when, so a member could
  be served by the faucet again early, and the answers to requests that were in flight. A
  wallet finds what became of such a request from the pool's tree, as it always could.

Tried: with no chain, that the venue's key opens a position's note from what a trade
publishes, that no other key does, that a later close marks it spent, and that a note with
no opening or with another position's is passed over. On a localnet, at the end of the
run of section 15.13: after a run in which positions were opened, closed, liquidated,
closed against a short pool and claimed, the program was stopped and started again on an
empty folder. It read back the one position that was open and nothing else. Then the mark
fell, and its keeper liquidated that position, which it knew only from the chain.

**The gap it showed, which is for Ben.** A keeper can liquidate only a position it can
open, and nothing on the chain makes a position's opening known. The ring program checks
a proof. It cannot check what a ciphertext holds. A member who makes both proofs
themselves and sends their own transaction, without our service, can open a position
whose note nobody else can open. No keeper could liquidate it and no maker could close it
against a short pool. Such a member would be paid when the position wins and would lose
nothing they had not already posted when it loses, for as long as they chose not to close.

This is the other side of section 15.9, where a keeper can keep a note's opening from a
member, and the same change settles both: the circuits fix the blinding of a position
note and of a settlement note to a value anyone can work out, and a position's commitment
is published when it is opened. Then every position's note can be opened by anyone from
what the chain shows, and a keeper needs no one's book. It costs some of section 14.7:
the chain would see each position's commitment, which names no one and is different for
every position. It is a change to section 14 and to the circuits, and it is Ben's to
approve. On a test instance with test tokens whose members all come through our service
it does not arise by accident. It should be settled before the ring holds anything of
value.

**Package 5 is built** as far as the approved design goes. What is next is that decision,
and package 6. Ben asked for the change to be designed, and section 17 is that design. It
publishes each note's blinding in place of fixing it, because the pool sets the blinding
itself.

## 16. The ring and the perps program

Ben approved this on 22 November 2026, in answer to "Approve section 16, the ring's entry
points in the perps program?": "Approve it". A change to it needs his approval, like any
rule here. It changes contract two: the perps program's entry points for the ring. As
first built, `TradeRing` moved no money, and that cannot stand once a member's position is
held to these rules. Four things were asked, in sections 16.1 to 16.4.

### 16.1 The perps program runs the rules for the ring's positions too

The rules are one set of functions (`program/core/src/collateral.rs`), and the perps program
is where they run and where a maker's pool is checked. The proposal is that this stays so
for a member's position. The ring names the position: its size, entry, margin and funding
index. The perps program runs the same function it runs for a public trader and moves the
money.

The perps program cannot see a member's note, so it takes the ring's word for those four
numbers, as it takes its word today for the size a member held. That word is a proof the
ring program has checked. So the ring program is as trusted as the perps program itself:
the platform registers one ring, and whoever can change that program can pay out of a
maker's pool.

Nothing new becomes public. A position's size, entry and margin were public when it opened,
because the fill was.

### 16.2 The till

Helius's pool takes a public deposit only from a token account whose owner signs. A maker's
pool belongs to the perps program, which is not in that call. So money between the ring's
notes and the perps program's accounts passes through one USDC account of the ring's
authority, the till. It is empty between instructions.

- **When the notes are owed** (a profit): the perps program pays the till, and then the pool
  transaction takes it in.
- **When the notes owe** (a loss, the fee, a penalty): the pool transaction pays the till,
  and then the perps program takes from the till what the rules say. If it is not there,
  the instruction fails.

The ring program works out the net amount beforehand with the same functions, to know
which order to call in. The perps program never relies on that: it moves what its own run
of the rules says.

### 16.3 The entry points

| Entry point | Called when | What the perps program does |
| --- | --- | --- |
| `TradeRing`, changed | a member opens a position | Fills on the maker's curve as now. Takes the taker fee from the till and shares it between the insurance fund and the treasury (section 4.9). Counts the position in the maker's traders' net lots and basis. |
| `CloseRing`, new | a member closes | Fills the other way on the curve. Runs `decrease` on the whole position at the member's limit. Pays the profit from the maker's pool to the till, or takes the loss from the till into the pool. Takes the fee. If the loss is more than the margin, the insurance fund pays the pool, and failing that the maker bears it. |
| `LiquidateRing`, new | a keeper liquidates | Checks the position is below maintenance. Runs `liquidate`. Takes the keeper's and the insurance fund's halves of the penalty from the till. Hands back the size closed and what is left. |
| `ReduceRing`, new | a keeper closes a winner against a short pool | Runs `reduce` at the mark and pays the till. |

Each hands back what it did as return data, as `TradeRing` does now, and the ring program
holds its proof to that.

Adding and removing margin need no entry point. Nothing leaves the ring. The ring program
checks a removal with the rules' own function and the market's terms.

### 16.4 Three choices in it

1. **A liquidation in the ring closes at the mark.** By section 4.5 the part closed fills
   on the maker's curve, and closes at the mark only if the curve refuses. In the ring a
   keeper builds the transaction before it runs, and the notes it writes carry fixed
   amounts. A curve fill is not known until it runs. The mark is. So the proposal is that
   the maker takes a liquidated member's lots at the mark, always. The member loses
   nothing by it. The maker does not earn its spread on those lots.
2. **A member's positions count in what their maker owes.** As built, a maker's `owed`
   leaves the ring's members out, because the perps program did not know their entries.
   With section 16.1 it does. So `required` and `floor` cover them like anyone else, which
   is what section 4.6 says.
3. **The fee is public.** It is an amount per lot, the size is public, and it is paid out
   of the pool to the insurance fund and the treasury.

### 16.5 What it leaves private

Who traded, what a member holds in their account, and which positions are one member's.
That is the table of `docs/privacy_rings.md`, section 2, with one row changed by section
14: a keeper, a maker and the house no longer see the member in a position's data.

A close can be matched to its open, as section 6 already accepts. So can each liquidation
and each change of margin: they name the position's terms.

### 16.6 What was not tried, and is now

Both points were tried on a localnet with the close (section 15.4).

- One pool transaction spends a member's note and the authority's note together and
  carries a public deposit or withdrawal.
- The longest instruction so far, a close, takes about 358,000 compute units of the
  1,400,000 a transaction may ask for: the ring's proof, the pool's proof, the perps
  program's call and its token transfers.

### 16.7 As built so far

`TradeRing` as changed, `CloseRing`, `LiquidateRing` and `ReduceRing` are built in
`program/collateral` and tested on a local SVM
(`program/collateral-tests/tests/program.rs`, the five tests of the ring).

- **Accounts, for all four:** the ring (it signs), the config, the terms, the maker, the maker
  market, the maker's pool, the ring's till, the insurance fund, the treasury and the token
  program. The till must be a token account of the mint that the ring's address holds.
- **`TradeRing` opens a position from flat** and must name a limit. The position enters at
  that limit, whatever better price the curve fills. A fill of less than the whole size is
  refused. It hands back the fill, the fee, the margin the position posts and the funding
  index it enters at.
- **`CloseRing` closes the whole position** the ring names, at the member's limit. It hands
  back the fill, the fee, what the member is paid, what goes to the pool, what the
  insurance fund paid and what the maker bears.
- **The order of the money.** In a close the pool pays the till before the fee is taken
  from it. So when a profit is more than the fee, the till needs nothing beforehand.
- **A member is in the maker's net lots and basis** at their limit, so `owed`, `required`
  and `floor` count them.

- **`LiquidateRing` liquidates the position** the ring names, part or all, by section 4.5
  with the part closed leaving at the mark (section 16.4). It takes one more account, the
  keeper's tokens, which may be any token account of the mint: any keeper may liquidate. It
  hands back the size closed, the mark, the size and the margin left open, what the member
  is left, what goes to the pool, the two halves of the penalty, what the insurance fund
  paid and what the maker bears.

- **`ReduceRing` closes a winner against a short pool**, as section 4.7 has it for any
  trader: the whole position the ring names, at the mark, only while the maker's pool is
  below its floor. The margin is in the ring's notes, so only what the rule pays above it
  crosses: the pool pays the till what it can, and the insurance fund pays the till the
  rest. It charges no fee and pays no keeper. It hands back the size closed, the mark, what
  the member is paid with their margin, what the pool paid, what the insurance fund paid
  and what stays unpaid.

The tests follow a profit, a loss, a loss beyond the margin with the insurance fund paying
what it holds and the maker bearing the rest, a profit the pool cannot pay, a till that is
one unit short, and a till that is not the ring's. For a liquidation they follow a position
that is healthy and refused, one liquidated in part twice as the mark falls, and one lost
beyond its margin and closed whole. For a short pool they follow a pool that covers its
maker and is refused, a losing position refused, a winner paid in full from the pool, and
one paid a share by the pool and the insurance fund together.

## 17. A position's note that anyone can open

Ben asked for this design on 23 November 2026, in answer to "Change the circuits so that
anyone can open a position's note and liquidate it?": "Yes, design it". He approved it the
same day, in answer to "Approve section 17, so I can change the four circuits?": "Approve
it". A change to it needs his approval, like any rule here. It changes section 14 and four
circuits. Where sections 14 to 16 differ from it, this section stands. Sections 17.9 to
17.11 say what of it is built.

### 17.1 What it has to do

Sections 15.9 and 15.18 found two gaps, and they are one fact seen from two sides. A note of
the authority's is spent by whoever can open it, and its opening is known only to whoever
wrote it and to those they tell.

- A keeper that is not ours writes the note a member needs next, and need not tell the
  member its opening (section 15.9).
- A member who sends their own transaction writes a position's note, and need not tell any
  keeper its opening. That position is never liquidated (section 15.18).

So the design has to make this true: every note of the authority's that exists can be
opened by anyone, from what the chain shows, and the ring program lets no such note be
written otherwise.

### 17.2 What the pool allows

Both sections proposed to fix a note's blinding to a value anyone can work out. The pool
does not allow that. Its own proof sets the blinding of every note a transaction writes,
from the first note the transaction spends and a random value the sender keeps private
(Helius's `spp_transaction/shared/transaction.go`, on every rail). A ring cannot choose it.

A ring can publish it. The ring's proof already holds the note's blinding as a private
value, because it hashes the note. Named among the proof's public values, it is bound to
the note by that same proof.

- **One blinding says nothing of another.** Each is a hash of the private value and of the
  note's place in the transaction. So the member's account note, which the same transaction
  writes, stays as closed as it is. The pool also has one value from which all of a
  transaction's blindings follow. Publishing that would open the account note's blinding
  too, and it is not proposed.
- **No two notes share a blinding.** A note is spent once, so what the pool derives from it
  is never the same twice. Two notes written for one position, one after the other, can
  never be taken for each other.

### 17.3 The change

**Every instruction that writes a note of the authority's states that note in the clear, and
whole.** Its proof takes the position's commitment and the note's blinding among its public
values. The program refuses the instruction when what it states is not what the proof and
the rules give.

| Instruction | The note it writes | What its data gains |
| --- | --- | --- |
| Open a position | the position | `K`, the note's blinding, the funding index it enters at, its margin |
| Add or remove margin | the position, again | `K`, the note's blinding |
| Liquidate in part | the position, smaller | `K`, the note's blinding, and what is left: its size, the funding index it is settled to, its margin |
| Liquidate whole, or `reduce_maker` | the settlement note | `K`, the note's blinding, what the member is owed |
| Close, Claim | none of the authority's | nothing |

A position's side, size and entry are in these instructions already, and so is its margin
wherever the position existed before. The maker and the market are the instruction's
accounts, and the pool's transaction names the tree the note goes into. What a keeper's
instruction leaves is worked out by the program today and not stated. The keeper has to know
it to write the note, so stating it asks nothing new of them, and the program holds the
statement to its own run of the rules.

No other instruction writes a position's note or a settlement note. A deposit's note has no
data, and every other circuit of the ring says what each note it writes is.

So each such instruction carries everything the note's hash is made of. From it anyone can:

- work out the note's hash, and find it among the hashes the pool's transaction published;
- work out the note's nullifier, because the authority's notes are spent with a key that is
  public by construction, and so see in any later transaction that the note was spent;
- make the pool's proof that spends it, inside one of the ring program's instructions.

A close and a claim write no note of the authority's. They spend one, and that shows as its
nullifier. Their circuits do not change.

**Four circuits change:** the opening of a position, the change of margin, the part
liquidated and the whole position ended. Each gets new proving and verifying keys. No key
has been made for devnet, so none is lost.

### 17.4 What follows from it

- **Any keeper liquidates any position, from the chain alone.** It needs no book of ours
  and no key. A member who sends their own transaction cannot keep a position from it:
  the program takes no position whose opening it was not given. This closes the gap of
  section 15.18.
- **A member needs no one's word for what a keeper left.** The smaller position, or the
  settlement note, is stated in the keeper's own instruction. This closes section 15.9.
- **The opening inside the note's ciphertext goes** (section 15.18). The service reads its
  book from the ring program's instructions, as any keeper does, and no longer checks a
  ciphertext before it proves. The venue's key no longer opens anything a keeper needs.
- **`ring/positions` stays,** so that a wallet in a browser need not read the chain itself.
  What it answers is then the chain's record, which the member can check anywhere.
- **Package 6 gets smaller.** The first two proofs of section 14.6 no longer have to show
  that a note is in the pool's tree: the chain states `K` with the position's terms and its
  trade, and the member proves only that `K` is of their owner hash and of a secret they
  know. The third still opens the account note. Section 14.6 would be written again on this
  footing before package 6 is built, and that text is Ben's to approve then.

### 17.5 What each party sees, after it

This is what the change costs of sections 14.7 and 16.5.

- **The chain sees each position's commitment.** It can follow one position from its
  opening to its end, exactly. Today it can already match a close, a liquidation or a
  change of margin to an opening by the terms they name, and cannot tell apart two positions
  with the same terms. After the change it can.
- **It still does not see** who holds a position, what is in an account, or which positions
  are one member's. `K` is a hash of the member's owner hash and of a key made from a secret
  that belongs to that position alone. Someone who knows a member's address cannot test it
  against a `K` without that secret.
- **A keeper sees what everyone sees.** Section 14.7 gave a keeper a position's terms and
  its `K`. That is now the chain's own record.
- **Our ring service** still sees everything while it makes the proofs, as today.

### 17.6 What is read and not yet tried

Read in Helius's source at the pinned release:

- The pool derives every blinding as section 17.2 says, on each of its rails.
- A note of a ring moves only when the ring program signs for it, in a transaction and in a
  merge, and the ring program has no instruction for a merge. With every opening public,
  that is all that stands between a position's note and a spend outside the rules. In
  principle it was so before, since a member and the service knew the openings. The build
  tries it: a spend of a position's note sent straight to the pool, made from its public
  opening, must be refused.

Not tried:

- The four circuits with their new public values, and the program's checks of what is
  stated.
- Reading the ring program's instructions back from an RPC, also when another program
  called the ring program.
- The size and the compute. Each of the four instructions grows by 64 to 90 bytes and by one
  hash on chain. Neither is measured.

### 17.7 Limits

- **It lets any keeper act. It does not make one act.** Someone still has to run a keeper.
- **A member must use a new secret for each position,** as the wallet does. A member who
  uses one twice shows the same `K` twice, and those two positions are then seen to be one
  member's. The proof refuses a `K` that is on the member's list, and does not refuse one
  that was on it before.
- **A keeper that starts from nothing needs the ring program's whole history.** An RPC that
  has dropped old transactions cannot give it the opening of an old position.

### 17.8 The order of the build

1. The four circuits, the program and the client code: each instruction states its note, and
   the tests refuse a commitment, a blinding, an amount or a term that is not the note's.
2. The keeper and the service read their book from the ring program's instructions. The
   opening in the ciphertext and the service's check of it are removed. On a localnet: a
   member sends their own trade without the service, and a keeper that was never told of it
   liquidates it. A keeper that is not the service's liquidates part of a position, and the
   member closes the rest knowing only what the chain shows. A spend sent straight to the
   pool is refused.
3. `ring/positions` answers from the chain's record.
4. Section 14.6 written again, and then package 6.

### 17.9 Built: step 1, each instruction states its note

The four circuits, the program and the client code.

- **The four circuits take one value more among their public values:** a hash of the
  position's commitment and of the blinding of the note written. The circuit works it out
  from the note it already holds, so a prover gives it nothing new.
- **`OpenPosition`** states the funding index the position enters at, its margin, its
  commitment and its note's blinding. **`AdjustMargin`** states the commitment and the
  blinding of the position note it writes. **`Liquidate` and `Reduce`** state the size left
  open, the funding index the position is settled to, the amount of the note written, the
  commitment and that note's blinding. For a whole ending the size is nothing and the
  amount is what the member is owed.
- **The program holds each statement to the rules before it checks the proof.** A margin or
  a funding index that is not the market's, or a size, an index or an amount that is not
  what its own run of the rules leaves, is refused with an error of its own, 624.
- **The proof holds the commitment and the blinding to the note.** Stated otherwise, the
  proof does not verify.

| Circuit | Constraints before | Now |
| --- | --- | --- |
| A position opened | 6,520 | 7,012 |
| A change of margin | 5,911 | 6,166 |
| A part liquidated | 3,849 | 4,104 |
| A whole position ended | 3,426 | 3,681 |

On a localnet, in one run (`rings/build/position.json`):

| | Compute units | Transaction | Bytes more than before |
| --- | --- | --- | --- |
| Open a position | 348,154 | 1,899 bytes | 80 |
| Add margin | 320,979 | 1,590 bytes | 64 |
| Liquidate a part | 295,062 | 1,662 bytes | 88 |
| Liquidate the whole | 291,730 | 1,662 bytes | 88 |
| A winner closed against a short pool | 283,277 | 1,597 bytes | 88 |

The compute moved by less than one part in a hundred, which is what it moves between two
runs of the same code.

Tried, with no chain: for each of the four circuits, a proof does not verify for another
commitment stated or another blinding, nor for the blinding of another note of the same
transaction (the account note's at an opening, the spent note's at a change of margin).
On a localnet, each of these was sent and refused:

- an opening that states another commitment, another blinding or the account note's
  blinding, and one that states another margin or another funding index;
- a change of margin that states another commitment, or the blinding of the note it spends;
- a liquidation that states another size left, funding index or amount, and one that states
  another commitment or blinding;
- a winner closed against a short pool that states a size left open, another commitment or
  another blinding, and a settlement note for one unit more than the rule pays, stated
  either way.

And the opening that landed was read back from its own instruction: the terms, the margin,
the commitment and the blinding it states give the hash of the note the pool holds, with no
key.

Not done in this step: nothing yet read a position from an instruction in place of a
ciphertext. That is step 2, in section 17.10.

### 17.10 Built: step 2, the book read from the instructions

A service that starts with no journal now reads its book of positions from what the ring
program's instructions state. It uses no key.

- **How it reads.** It asks the pool's indexer for every transaction of the ring, as
  before, which gives what each published and spent. For each it asks the RPC for the
  transaction itself and takes the ring program's instructions out of it, those the
  transaction named and those another program called. An instruction that writes a note
  of the authority's states it, and the service reads the two accounts it names, once
  each, for the maker's key and the market.
- **Nothing is taken on trust.** A statement is booked only as the note it gives, and only
  if the pool's record holds that note's hash for the same transaction. A note is spent if
  any transaction of the ring carries its nullifier.
- **The opening is gone from the ciphertext** (section 15.18), with the service's check of
  it. A position's note is still encrypted to the venue's key, because the pool asks for a
  reader. Nothing reads that ciphertext.
- **The ring's transactions are of Solana's version 1,** which an RPC gives only as bytes.
  The service reads the message from the bytes, and what other programs called from the
  RPC's own record of the run.

Tried with no chain: each of the four instructions is read back as the note it writes, a
close and a claim as none, and data that is cut short, runs on or names too few accounts
as none. A statement of another amount, blinding or position is booked as nothing, and so
is a true statement said of another transaction.

On a localnet:

- **A position the service was never told of.** The service took one long over HTTP. A
  second was proved and sent from the test's own process, on a journal the service does
  not have. The service's book held one. Started again on an empty folder, it read both
  from the chain. The mark fell, and its keeper liquidated both.
- **A keeper's own words open what it writes.** At each liquidation in the run of section
  15.6, the keeper's instruction was read as any reader would read it: the terms left, the
  amount and the blinding it states give the hash of the note the pool then held.
- **A spend sent straight to the pool is refused.** The pool's transaction of a valid
  liquidation, sent to the pool without the ring program, did not land. The same
  liquidation through the ring program then did.

Limits of what is built:

- **As built in this step, a service that is running did not look for positions that
  others open.** Step 3 does that (section 17.11).
- **Reading the whole record is one call to the RPC for each transaction of the ring.** On
  a test instance that is small. It grows with the ring's history.
- **The member in the localnet run still learns what a keeper left from the service.** The
  wallet in a browser reads no chain. What the service tells it is now what the chain
  states, and step 3 makes the service answer from the chain.

### 17.11 Built: step 3, the running service follows the chain

Before each pass of its keeper, the service reads the chain as in section 17.10 and takes
into its book what others did. So `ring/positions` answers from what the chain shows, also
for what this service never proved.

- **A note that stands and that the book never held is booked:** a position someone opened
  past this service, or what another keeper left of one.
- **A position whose note is spent, with nothing standing in its place, leaves the book:**
  its member closed it elsewhere, or it was ended and claimed.
- **What a keeper left leaves the book once its note is spent:** it was claimed.
- **A note the book once held is never booked again.** The indexer can run behind the
  service's own transactions. A position the service has seen closed is not brought back
  by a reading that still shows its note.
- **The RPC is asked for each transaction once** while the service runs. After a start it
  asks for all of them again.

The keeper runs only with `--keeper-seconds`, and the service follows the chain only then.

Tried with no chain: a book of three positions and one ending, against a chain on which
another keeper liquidated one in part and ended another, a member closed the third
elsewhere, the ending was claimed, a new position was opened, and one was opened, ended
and claimed between two readings. The book came out as the chain stood. A note the book
had seen spent was not brought back, and a note the chain did not show yet was left alone.

On a localnet, in the run of section 17.10: the service held one position in its book. The
second long, which it was never told of, was in its book within a pass of its keeper, with
no restart, and it then answered the wallet for both.

Limits:

- **Each reading asks the indexer for the whole of the ring's record.** That is one paged
  call a pass. It grows with the ring's history, and a ring of any size needs it read from
  where the last reading stopped.
- **What another keeper did was not tried on a localnet,** because the only keeper there is
  the service's own. It is held to by the test with no chain.
- **A wallet in a browser still asks the service.** It reads no chain itself. What it is
  told can now be checked against the chain by anyone.

Step 4 is section 17.12: section 14.6 written again on this footing, for Ben to approve.
Package 6 follows it.

### 17.12 Step 4: section 14.6 written again

Ben approved this text on 23 November 2026, in answer to "Approve section 17.12, the new
text of the three proofs?": "Approve it". It is the new text of section 14.6, the three
proofs a member gives an auditor, on the footing of section 17. It stands in place of
section 14.6 and of the last three rows of the table in section 7. Section 17.13 sets out
one thing found in it since, which he decided before the third proof was built.

What section 17 changed for an auditor: the chain now states every position's commitment
`K` with its terms, its margin and each note written for it. So whether a position
stands, what it holds and which transaction opened it are read from the chain by anyone.
What the chain does not say is whose `K` it is. That is all a member still has to show.

Each of the three comes with the member's signature, by the key of their shielded
address, over a value the auditor chooses. So what is shown to one auditor cannot be shown
to another as made for them, and the ring service cannot show it in the member's place.

1. **This position is mine, and these are its terms.** No circuit. The member gives the
   auditor the position's close key, which is `Poseidon("WCLS", secret)` and not the
   secret. The auditor works out `K` from the member's address and that key, and reads
   the position's terms and its state from the chain. The close key opens this one
   position and nothing else: it closes nothing, and it says nothing of the member's
   other positions.
2. **This trade on chain was mine.** The same, and nothing more. The trade is the
   transaction whose instruction first stated `K`, which the auditor finds on the chain.
3. **These are all my positions.** One circuit. The proof opens the member's account
   note without showing its balance. It shows that the note is the account note of the
   member's address, that it is in the pool's tree and unspent at roots the auditor reads
   from the chain, and what its list of 16 places holds. The list is public to the
   auditor. For each `K` on it the auditor reads from the chain what stands: a position,
   with its terms, or what a keeper left. The auditor adds up whatever total they want.

Why the third is enough: section 14.5 still holds. A member has one account note, a
position cannot be opened without going onto its list, and it leaves the list only when
its member closes or claims it. So the list is never short.

What this changes against section 14.6 as approved:

- **Two of the three need no circuit.** As approved, each opened a position's note inside
  a proof and showed it in the pool's tree. The chain now shows that itself.
- **The third is one note and not seventeen.** As approved, it opened the account note
  and up to 16 position or settlement notes in one proof.
- **The auditor learns each `K` they are shown.** As approved, the third proof showed the
  terms of every open position and kept each `K` private. With a `K` the auditor can
  follow that position on the chain afterwards, until it ends. They learn nothing of a
  position opened later.
- **A member's signature is asked for.** As approved, knowing the secrets was enough, and
  the ring service is sent those when it makes a member's proofs.

Read in Helius's source at the pinned release and not yet tried: its circuit library has
one check that a note is in the tree and unspent at two given roots, its indexer gives the
proof that a nullifier is unspent, and a shielded key signs a message.

Limits, as section 14.10 has them: it is per shielded key and not per person, and a proof
says what was true at the roots it names.

What package 6 would then be:

1. The circuit of the third proof, and its keys.
2. In the member's wallet: the close key of a position given out, the third proof made,
   and the signature over an auditor's value.
3. A program for the auditor, which reads the chain as a keeper does and checks what it
   is given: `K` from an address and a close key, the proof, and the signature.
4. Tried with no chain and on a localnet: a member with two open positions and one that a
   keeper ended. Refused: another member's close key, a list with a position left out, a
   proof made at roots before the last trade, and a signature over another value.

### 17.13 Found before the third proof was built: what "unspent" takes

Ben decided this on 24 November 2026, in answer to "Give the auditor the account note's
nullifier in the third proof?": "Yes, give it". So the proposal below is the rule, and
where section 17.12 says the auditor learns nothing of a position opened later, that
holds from the member's second transaction after the audit. The first two proofs do not
depend on it.

The third proof of section 17.12 shows that the member's account note is unspent. Read
again in Helius's source, their check of that has two halves, and it is sound only with
both:

- a proof that the note's nullifier is not in the pool's nullifier tree;
- a look at the chain, that no nullifier account exists for it.

The second half is there because a spend does not reach the tree at once. Its nullifier
waits in a queue, and Helius's own service puts the queue into the tree in batches, of
4,999 nullifiers by default. Until then only the nullifier account shows the spend. That
account is found from the nullifier, so whoever looks for it must be given the nullifier.

So the proof as section 17.12 has it, with the nullifier kept private, can be made from an
account note the member spent some time ago, for as long as its batch has not gone in. A
member could trade and then show the list from before the trade. Section 14.10 calls this
"the last moments before those roots". In a quiet pool it is far longer than moments. The
same held for section 14.6 as first approved.

**What I propose:** the third proof gives the auditor the account note's nullifier. The
auditor's program checks that no nullifier account exists for it, and that both roots are
in the tree's own history. The proof is then sound at the moment it is checked.

**What that costs:** the auditor can recognise the one transaction that next spends that
account note, when it happens. That is the member's next trade, close, claim, change of
margin, funding or withdrawal, and the auditor sees of it what the chain sees: a new
position's commitment, or where a withdrawal is paid. They can follow nothing after it,
because the note that transaction writes has another nullifier. Section 17.12 says the
auditor learns nothing of a position opened later, and with this change that is true only
from the second transaction on.

A member who minds makes one transaction of no consequence after an audit, before
anything else. The wallet could do that itself. The auditor then sees only that the
account was touched.

**The other way** is to keep the nullifier private and say that the third proof is only as
fresh as the pool's batches. I do not recommend it: the auditor cannot tell how far behind
the batches are for this one note.

### 17.14 Built: the first two proofs

The two that need no circuit, as section 17.12 has them. The third is section 17.15.

- **The wallet shows a position** (`show_position`, and `showPosition` in a browser). It
  gives the member a short statement to hand over: their address, the position's close
  key, the auditor's value and their signature over that value and the position. It is
  made on the member's device and sent to no one. Any position the wallet holds can be
  shown, also one that is closed.
- **The auditor runs `whether-ring-audit`.** `challenge` prints a new value for the member
  to sign. `position` checks the statement against that value, works out the commitment,
  reads the ring's instructions from the chain as a keeper does, and prints the trade that
  opened the position, with its terms, and where it stands now: open with what it holds,
  ended with what waits to be claimed, or gone. It reads the chain and sends nothing, and
  it holds no key.
- **What is signed** names the ring, the auditor's value and the position. A signature
  for one of them is none for another.

Tried with no chain: a statement holds only for the value it was made for, only under the
address whose key signed it, and only for the close key that was signed. The wallet built
for a browser makes the same statement as the native one, byte for byte. A position's
history is read as its trade and the note that stands for it now, through a liquidation
in part, an ending, a claim and a close.

On a localnet, with the auditor's program run as its own process: it read the member's
second long of section 17.10 from the chain, with the trade's signature, maker, market,
size, entry and margin as the trade's own answer gave them, and found it open. After the
keeper's liquidation it read the same trade and what the keeper left. It refused the
statement checked against another value, the member's statement under another address,
and the position's close key shown by someone else under their own address, for which the
chain holds no position.

Limits:

- **The auditor's program trusts the RPC and the indexer it is pointed at** for what the
  chain holds. An auditor points it at ones they trust.
- **A market is shown by its number and its tenor in days.** The chain holds no market
  names. The platform's registry has them.
- **The screen has no button for it yet.** The wallet's script has the call.

### 17.15 Built: the third proof

"These are all my positions", as section 17.12 has it, with the account note's nullifier
given to the auditor, as section 17.13 decides.

- **A tenth circuit, `audit`.** It opens the member's account note and says: this is an
  account note of the ring, in USDC, in the instance's tree, owned by this owner hash, with
  this list. It is in the pool's tree at one root, and this is its nullifier, which the
  nullifier tree does not hold at another root. The owner hash is opened to the member's
  nullifier secret, so the nullifier is the note's own and not one the prover chose. The
  note's amount, which is the member's free balance, stays private. It has 21,790
  constraints, most of them the two paths through the pool's trees, which is Helius's own
  check. The auditor's value is among its public values.
- **No instruction checks it.** The auditor's program does, off the chain. Its verifying
  key is made by the same setup as the other nine and sits beside them. It is not in the
  ring program as built for the chain, which was checked in the built file.
- **The wallet signs first, then asks for the proof.** `ask_account` signs the auditor's
  value, the note's nullifier and the whole list with the key of the member's address.
  The proof needs a prover, which a wallet does not carry, so the ring service makes it,
  as it makes the proofs of a member's requests (`POST api/ring/audit`). It is sent the
  note opened and the member's nullifier secret. `shown_account` puts the statement
  together: all of it is the wallet's own but the proof and its two roots. In a browser
  both are one call, `showAccount`.
- **The service proves only what a member signed for.** It refuses an ask whose
  signature is not the member's, a note the pool's tree does not hold, and a note that is
  spent. It sends nothing and records nothing.
- **The auditor runs `whether-ring-audit account`.** It checks that the statement was made
  for its value, the member's signature, and the proof. Then it reads the chain: both
  roots are among those the pool's tree account holds, and no nullifier account exists for
  the note. Then it reads each position on the list from the ring's record, as `position`
  does, and prints the trade that opened it and where it stands. The balance is not
  shown.

Tried with no chain. The circuit proves a true account note, and the auditor's key takes
the proof for its own public values only. The statement is refused for another auditor's
value, also when the member signs again for it. It is refused for a list with a position
left out, or one added, also when the member signs the changed list. It is refused under
another member's address, and with its nullifier, either root, the tree or the asset
changed. The circuit refuses a nullifier that is not the note's, a nullifier secret that
is not the owner's, a note whose nullifier the tree holds, a root the note is not under, a
plain note, a note with data, a note of another ring or another asset, and another
member's account note. The auditor's check of the chain refuses a root the tree account
does not hold and a note that is spent. The wallet built for a browser asks and hands
over what the native one does, and what it hands over names no amount and nothing the
service was sent to prove with.

On a localnet, with the service and the auditor's program each as its own process:

- The member held two open longs, one of them never told to the service. The auditor's
  program read both from the account's list, each with its own trade, and nothing that
  the member had closed or claimed before.
- Refused: the statement checked against another value. The statement with one position
  left out. The same signed again by the member for the shorter list, where the proof
  does not hold. The statement under another address. Refused by the service: a member
  who asks it to prove their account with a position left off the list, because the tree
  holds no such note, and an ask signed by someone else.
- The keeper cut both longs, and then ended both. The same statement held each time,
  because a keeper spends nothing of the member's, and the auditor read what the keeper
  left: two smaller positions, then two ended ones with what each left to claim. The list
  runs behind, as section 14.2 says, and the auditor is not misled.
- The member claimed one. That spent the account note. The auditor's program then refused
  the statement as spent, although its proof still verifies at its old roots. This is the
  case section 17.13 is about. The service refused to prove the old note again.
- A new statement for a new value held. Its list was one position shorter.

What section 17.12 listed to be tried was a member with two open positions and one that a
keeper ended. What was tried is the above: two open, then both cut, then both ended, then
one claimed.

Limits:

- **A statement of the account is checked soon after it is made.** The pool's tree account
  holds the last 500 roots of the tree of notes, and takes a new one in each slot in which
  the tree changed. In a busy pool that can be a few minutes. A statement whose root has
  gone is refused, and the member makes a new one.
- **The auditor can tell when the member next uses the account,** as section 17.13 says.
  The wallet does not make a transaction of no consequence after an audit by itself. A
  member who minds takes a small amount out, or puts one in, before anything else.
- **The service sees who asked to be audited,** as it sees every request. It learns the
  auditor's value and nothing of the auditor.
- **The wallet does not check the proof it is handed.** The auditor does. A service that
  answered with a false proof would only waste the member's time.
- **Not tried on a localnet:** a root that has left the tree account, which takes 500
  changes of the tree, and a nullifier that has reached the nullifier tree, which takes a
  batch of 4,999. Both are tried with no chain.
- **The screen has no button for it yet.** The wallet's script has the call.
- **The auditor's program trusts the RPC and the indexer it is pointed at,** as in section
  17.14.

With this, section 17 is built as far as it was designed.

## 18. What Ben decided on 24 November 2026, and what follows

Before the perps program goes to devnet, Ben was asked the five questions of
`docs/perps_devnet.md`, section 1. His answer, whole:

> the margins by tenor will need to be worked out based on usage for the safety of the
> platform, the insurance fund's share should start at 10% and the target should be based
> on open interest with the fee variable once above target with first capital tbd. the
> mark should be able to move as much as an outsized weather event is reasonably possible
> within 5 standard deviations or so. the platform's key and a keeper key may sit on the
> host, we will figure out full opsec for mainnet. the update of the house may be many
> transactions.

Sections 18.1 to 18.5 take each in turn: what he decided, what is built already, and what
it needs. Two of them need a change to the program. Those are sections 18.2 and 18.3.
Ben approved both the same day, in answer to "Approve the two program changes of sections
18.2 and 18.3?": "Approve both".

### 18.1 The margins by tenor

**Decided:** they are worked out from usage, for the platform's safety. No multiple is
fixed now.

**What that means for an instance that starts with no usage.** It starts on the
multiples of section 13.9 and 13.12: 24 and 12 daily moves at 1D, 16 and 8 at 3D, 12 and
6 at 1W, 8 and 4 from 2W out. They are in the example numbers file. That they are the
starting values is my reading, and he did not say it.

**How they are worked out from usage.** The measure is the one of section 8: of the
positions liquidated, the share that ended with the margin gone. The target there is
fewer than 1 in 1,000. Two things give it:

- The chain. Every liquidation is an instruction of the program, and one that ends with
  the margin gone draws on the insurance fund or leaves the maker short.
- The simulator, run again on the instance's own log in place of the assumed flow of
  section 13.6 (`maker margins`, `maker sim --collateral`).

The platform publishes margins as amounts per market and tenor with every price update,
so a new multiple needs a new numbers file and nothing else. Not built: a report that
reads the liquidations of a running instance and gives that share by tenor.

### 18.2 The insurance fund

**Decided:** its share of the fee starts at 10%. Its target follows open interest. Above
the target the fee is variable. Its first capital is not set yet.

**What is built.** The fund's share and its target are two numbers given once, when the
program is initialized, and nothing changes them after. Below the target the fund takes
its share of every fee. Above it the fund takes nothing and the treasury takes all
(section 4.10). Open interest is on the chain already: each maker's account for a market
holds the lots its traders have open, long and short, and anyone can add them up.

So of the four things he decided:

- **10%** needs nothing but the number: `--fund-share 0.1` at `initialize`.
- **First capital not set** needs nothing. The fund starts at zero, and the last lines
  of sections 4.5 and 4.7 apply until it is funded.
- **A target that follows open interest** cannot be had as built. A target fixed at
  `initialize` is a sum, and section 13.9 already found that what the fund needs grows
  with open interest.
- **A fee that is variable above the target** is half there. The platform already
  publishes the taker fee for each market with its terms, and may publish another at
  any time. What it cannot change is the fund's share.

**The change, approved.** One new instruction, `SetFund`, which only the platform
signs. It sets the fund's target, its share of the fee below the target and its share
above it. Nothing else in the program changes.

The publisher then sets the target at each pass, from what the chain holds:

```
target = k × the maintenance margin of all open interest
```

The maintenance margin is the measure because the fund pays what is still owed once a
margin is gone. `k` is a number in the platform's file, like a margin's multiple, and
like them it is worked out from usage: section 13.9's first figure is the worst day's
draw, 240 to 306 on about 300 positions opened a day.

"Variable above the target" I read as: above it the fund's share is a number the
platform sets, which may be nothing, and the taker fee may be lowered. He may have meant
only the second, which needs no change. `SetFund` covers both.

What it costs: the target and the shares become numbers the platform can change at any
time, where today they are fixed for good. The platform still cannot take anything out
of the fund.

### 18.3 The mark's largest move

**Decided:** the mark can move as far as an outsized weather event can reasonably go,
about five standard deviations.

**What a standard deviation is here.** A market's daily move is the standard deviation
of its own distribution over the square root of its window's days. So five standard
deviations is `5 × √days` daily moves: 5 at 1D, 8.7 at 3D, 13.2 at 1W, 18.7 at 2W, and
from there 27 to 214.

**Measured on the host's first ten days** (`python -m wat marksteps`, 134 price files, 11
to 21 November 2026). A step is the change of one market's fair value from one price
file to the next.

| Tenor | Five standard deviations, in daily moves | Largest step from news, in daily moves | Steps from news past five standard deviations | Rolls past five standard deviations |
| --- | --- | --- | --- | --- |
| 1D | 5.0 | 4.08 | 0 of 10,448 | 95 of 849 |
| 3D | 8.7 | 3.94 | 0 of 10,448 | 16 of 849 |
| 1W | 13.2 | 5.64 | 0 of 10,448 | 0 of 849 |
| 2W | 18.7 | 6.91 | 0 of 10,448 | 0 of 849 |
| 1M to 5Y | 27 to 214 | 4.94 | 0 of 62,688 | 0 of 5,094 |

- **No forecast change came near five standard deviations.** The largest was 4.08 at 1D
  and about 2 at the other short tenors. So a limit there never holds back real news,
  which is what section 8 asks of it.
- **From one month out, five standard deviations is no limit.** It is 27 daily moves and
  more, where the largest step of any kind was 6.35. A bad publication would pass.
- **The roll is what goes past it.** At 1D the window moves on to another day's weather,
  and that step was more than five standard deviations at one roll in nine. It is not a
  weather event. It is known the day before, and funding charges it.

**Proposed for the numbers file:** five standard deviations, and never more than 20
daily moves: 5 at 1D, 8.7 at 3D, 13.2 at 1W, 18.7 at 2W, 20 from 1M out. The file takes
one multiple for every tenor today, so the publisher would take one per tenor, as it
does for margins. That changes no rule.

**The change to the program, approved.** When terms with a later issue day are
published, the program adds the day's funding and then moves the mark, under the same
limit as any other update. A mark held short at a roll is wrong against the position's
funding: the long has paid for the whole roll and is valued on part of it. At 5 daily
moves that would be one 1D market in nine at each roll, for as long as a keeper takes to
move the mark again, and a position could be liquidated in that time. The change: at a
roll the mark first moves by the roll the platform publishes, which is what funding
charges, and the limit is on what is left. With the roll made from the forecast, what
is left at 1D was 0.37 daily moves at the median and 2.34 at the 95th percentile
(`docs/roll_and_margin_move.md` on `claude/maker`).

**One thing this rests on.** The roll the platform publishes must be the one made from
the forecast. That is in the pricing code since 21 November 2026 and is not deployed on
the host. With the roll as the host still makes it, the step less the roll was past five
standard deviations at 151 of 849 rolls at 1D, more than the step itself. So the limits
of 5 at 1D and 8.7 at 3D are for a host that has taken that deploy. Until then those two
tenors keep 20 daily moves.

### 18.4 The platform's key and a keeper's key on the host

**Decided:** both may sit on the host. The security of keys for mainnet is worked out
later.

This is decision 4 of `docs/perps_devnet.md`. It is for the devnet instance and for
devnet keys, as the house's key and the relayer's were on 13 November 2026. Nothing is
decided for any other cluster, and nothing is sent on one.

### 18.5 One update across many transactions

**Decided:** the house's update may be many transactions.

So what `docs/perps_services.md`, section 3, built stands: an update that stops part way
leaves the markets before it on the new prices and the rest on the old, and the maker
publishes again. This closes point 7 of `docs/maker_build_notes.md`, section 3.

### 18.6 What is still open

- `k`, the fund's target as a multiple of the maintenance margin of open interest.
  Still open: section 19.1 has what Ben said of the fund's target since, which is a goal
  for its growth.
- The fund's first capital. Decided since, as far as it can be: section 19.2.
- Which reading of "variable above the target" he meant. What is built covers both.
- Whether the starting margins of section 18.1 are the ones he wants an instance to
  start on.
- The deploy of the pricing step that makes the roll from the forecast, which the limits
  of 5 at 1D and 8.7 at 3D wait for (section 18.3).

### 18.7 Built: the two changes

Both are in the program, the rules it shares with the simulator, the Python reference
those rules are held to, and the services.

**The fund (section 18.2).**

- `set_fund` is the program's instruction 24. Only the platform signs it. It sets the
  target and the two shares and moves no money. The config account is the size it was:
  the share from the target up took eight bytes that were free, and reads as nothing on
  an instance initialized before.
- The fee is split by one rule: below its target the fund takes its share, and that
  never carries it past the target. It never takes less than its share from the target
  up. With that share at nothing the rule is the one of section 4.10.
- The publisher sets the fund where the platform's numbers name it: the two shares, and
  a target of `k` times the maintenance margin of everything open, read from the chain.
  It does so at the end of each pass and every ten minutes between. A target within a
  hundredth of the chain's is left alone, so it does not send for every lot.
- `perps-setup set-fund` sets it by hand, and `perps-setup show` prints it with what is
  open.

**The mark at a roll (section 18.3).**

- When `publish_terms` carries a later issue day, the program adds the day's funding and
  moves the mark by the same roll, the one published for the day that is ending. Then it
  moves the mark as at any update, under the limit of the new terms.
- The numbers file takes the mark's limit by tenor. The example has 5, 8.7, 13.2 and
  18.7 daily moves for 1D, 3D, 1W and 2W, and 20 for the rest.
- The simulator does the same, with `mark_with_roll=0` for the rule as it was.

Tried on the local SVM, with the program's own build:

- Only the platform sets the fund: a stranger, a maker and the upgrade authority are
  refused, and so are a share above all of it and a target below nothing. Setting it
  changes no balance. A fee is then split as the rule says below the target, just below
  it, at it and above it, with the target raised and with it at nothing.
- A step of 20 on an unchanged issue day is held to the limit of 6. The same step at a
  roll, where the platform had published a roll of 20, is not: the mark lands on the new
  fair value in the instruction that adds the funding. What the roll did not say is
  still held, and a published roll the fair value did not follow carries the mark out
  and lets it back only at the limit.
- The publisher sets the fund's target as positions open: nothing while nothing is open,
  120 for two lots that hold 60 each, 180 for three, and it leaves a change of a third
  of a hundredth alone. The fund takes none of the first fee and its tenth of the next.

Tried on a local validator, each program as its own process: the set-up tool sets the
fund for the platform and refuses the house, `show` prints it, and the publisher sets
the target from what is open and sends nothing the second time. The ring's tests pass on
the program as rebuilt.

**What the simulator says of the mark's change on the host's ten days.** With the
margins and the flow of section 13 and one seed:

| The mark's limit | The mark at a roll | Updates held short | The longest a mark was behind | Margin gone |
| --- | --- | --- | --- | --- |
| 5 | as it was | 288 | 544 s | 2.96% |
| 5 | by the roll first | 320 | 1,813 s | 2.96% |
| 20 | as it was | 9 | 121 s | 2.89% |
| 20 | by the roll first | 11 | 424 s | 2.89% |

On this capture the change does not help, and the mark is held a little more often with
it. The capture holds the roll as the host still publishes it, which at 1D is further
from the step than nothing at all (section 18.3). The change takes off the mark what
funding charges, so it is as good as the published roll is. In a test where the roll is
right, the rule as it was liquidates longs who have paid for a move they are not yet
valued on, and the rule as it is touches no one. It could not be measured on the roll
made from the forecast, because no capture holds that roll yet.

Limits:

- **The platform can change the fund's target and shares at any time.** It could set the
  share to nothing. It cannot take money out of the fund.
- **Between two settings the target is a sum.** Open interest that doubles in under ten
  minutes is met by the old target until the publisher's next look.
- **A wrong roll moves the mark the wrong way first.** It comes back at the limit, a
  step at each keeper's pass.
- **The old program on a running instance would need an upgrade for these.** No instance
  runs, so nothing is to be moved.

## 19. What Ben decided later on 24 November 2026

Asked for the fund's target multiple, the fund's first capital, whether to skip the first
ring, and which markets the ring lists, Ben answered:

> The fund's target should be to 2x capital, the fund is starting with limited capital
> (would fundraise an initial fund if it can be shown to be profitable in testing), the
> first ring shouldn't be skipped, we need to host the full range of markets.

He then gave the instance a Helius account on its free plan, and wrote:

> It is a free plan so make sure you dont blow through the usage, we need to optimise our
> RPC usage

Sections 19.1 to 19.5 take each in turn.

### 19.1 The fund's target

**Decided:** the fund is to grow to twice its capital.

I first read "2x capital" as the multiple of section 18.2, twice the maintenance margin of
everything open, and set the example numbers file so. That was wrong. Asked which he
meant, Ben answered the same day:

> I meant that the fund's target growth rate is 2x

So it is a goal for the fund's growth, and not the level the program holds the fund to.
The example numbers file is back at a target of 1, which is a starting value and not his,
and `k` is open again (section 19.6).

**What the goal is measured by.** What the fund holds, against what was paid into it.
Both are on the chain: the fund is a token account, and it is paid into by
`perps-setup fund-insurance` or by a plain transfer of tokens. Not built: the report that
sets one against the other, which is the report of section 19.2. He has not said over
what time the fund is to double.

**What the goal asks of the program's target.** Below its target the fund takes its
tenth of each fee, and from the target up it takes nothing (sections 4.10 and 18.2). So
a fund whose target sits below twice its capital cannot double from fees. I set out two
ways to make the two agree: a target never below twice what was paid in, or a share of
the fee from the target up. Ben answered the same day:

> The insurance fund needs to grow from fees to the target in order to support the growth
> of the protocol

and, asked what the target is twice of, chose "A growth goal only": 2x is a goal for how
far the fund grows, and not a number in the program.

So the rule of section 18.2 stands as it is built, and neither of the two ways is taken:

- The fund grows from fees, a tenth of each, up to its target and no further.
- The target follows what is open, so it rises as the protocol does, and the fund with
  it. That is what the target is for.
- Whether the fund doubles is then a matter of how far the target rises, which is `k`
  times the maintenance margin of everything open. `k` is still his to set, and the
  example's 1 is a starting value.

### 19.2 The fund's first capital

**Decided:** the fund starts with little. A first fund is raised if testing shows the
platform to be profitable.

On the devnet instance the fund holds test tokens, so "little" there is whatever the
set-up step pays in, and nothing is at stake. Until it is funded the last lines of
sections 4.5 and 4.7 apply: a liquidation that leaves a loss the fund cannot pay leaves
it with the maker.

**What "shown to be profitable in testing" needs.** Two things can show it, and neither
is a report yet:

- The chain. The treasury takes the platform's share of every fee, the fund takes its
  share and pays what a gone margin leaves, and the house's pool holds its result. All
  three are balances anyone can read. Not built: a report that reads them over a period
  and sets the fees taken against what the fund paid out.
- The simulator, on the instance's own log in place of an assumed flow (section 18.1).

What is known today is from the simulator on an assumed flow: the house earns from
traders who know nothing and loses more than that to traders who see a forecast before it
has repriced (`docs/maker_tuning.md`). That is the house maker's result and not the
platform's, whose income is the fee.

### 19.3 The first ring is not skipped

**Decided:** the first ring goes to devnet. It is the ring Ben decided on 22 November
2026 would go live first: a minimal rule of its own on plain notes, against the first
perps program. It is on `claude/devnet`, with its runbook (`docs/devnet.md` there), and
is not on this branch (section 15.14).

Three things follow:

- **The two rings run one after the other.** They cannot be installed together as built:
  both are served under `/devnet/`, both listen on port 3192, both install the nginx
  snippet `whether-weather-devnet.conf`, and both run the pool's prover on port 3193. The
  first ring is also deployed with the site: its deploy needs the site's release to be the
  same commit. Running them side by side would have meant a path, a port and a snippet of
  its own for the ring on account notes, with its screen served by its own service. Asked
  "Run the two rings one after the other, with nothing more to build?", Ben answered on
  24 November 2026: "One after the other". So the first ring goes up first and is taken
  down before the ring on account notes is installed (`docs/ring_devnet.md`, section 10).
  That install stops, and changes nothing, while a unit of the first ring runs or is set
  to start with the host. What that costs: one ring is shown at a time, and what the
  first ring left on devnet, its positions in test tokens, is kept by no one once it is
  down.
- **The first ring does not hold the full range.** It lists eight markets at three
  tenors, because its program takes one price update in one transaction. The full range
  of section 19.4 is on the perps program with collateral and on the ring on account
  notes.
- **The first ring's services do not fit the free plan of section 19.5.** Its link asks
  the RPC twice a second, which is about 190,000 credits a day on a plan of 33,000. Its
  settings name the RPC and the pool's indexer apart, so it can have Solana's own devnet
  RPC, which counts no credits, for the first, and Helius for the second. That has not
  been tried. Or it is given the changes of section 19.5, on its own branch.

### 19.4 The full range of markets

**Decided:** every market is hosted.

- **The perps program** already lists every market and tenor of the price file: 85
  markets at ten tenors. What that costs in transactions is in `docs/perps_services.md`,
  section 5, and in devnet SOL in `docs/perps_devnet.md`, section 4.
- **The ring on account notes** lists what its listing names. The tool that writes the
  listing now takes `all` for the markets and for the tenors, which is every one the
  platform's registry holds (`whether-ring-setup listing`). Nothing in the ring's service
  is counted by market: a listing is a file, the service reads a market's accounts when
  it is asked for a quote, and the keeper reads the accounts of open positions only.
- **The first ring** does not (section 19.3).

### 19.5 The RPC, on a plan that counts requests

The instance is on Helius's free plan: 1,000,000 credits a month, about 33,000 a day.
A request is one credit. All the accounts of a program in one request are ten, and so is
a read of the pool's indexer. A proof made by Helius would be 1,000, which is one more
reason the pool's prover runs on our own host (`docs/ring_devnet.md`, section 9).

As first built, the perps services and the ring's service would have used about two
million credits a day, nearly all of it on a chain where nothing had happened.

**What was built.** For the perps services it is in `docs/perps_services.md`, section 10.
For the ring's service:

- **Two small questions before any reading.** A pass of the keeper asks which transaction
  last named the ring's program and which the perps program. While both are the ones the
  chain was last read under, with nothing then left to do, the pass ends there.
- **The ring's record is read only when the ring's program was named,** and on every
  pass for a minute after, because the pool's indexer learns of a transaction a little
  after the chain confirms it. A change to the perps program alone, such as a mark that
  moved, has the book passed over and the record left unread.
- **One request for the book.** The accounts the rules read for every open position are
  asked for together: each market's terms, each maker, the pools and the fund. They were
  three requests a position. They are read again after a transaction of the same pass,
  which moves them.
- **The keeper waits a minute after a pass that left nothing to do,** and ten seconds
  after one that did something or left something waiting.
- **The indexer is asked again after half a second,** not a fifth of one, for a proof it
  did not yet have. It takes two requests a second.
- **It is read whole once an hour** whatever the chain says.
- **Once an hour the service says** what all of it asked of the RPC and of the indexer,
  and what that costs.

- **The keeper's reading of the accounts is not taken from before the newest transaction
  it was told of.** It names that transaction's slot, and a node of the RPC that has not
  reached it refuses and is asked again. The perps services do the same for every reading
  (`docs/perps_services.md`, section 10).

What it comes to is in `docs/perps_services.md`, section 10: about 19,000 credits on a day
with thirteen price files and no visitor, of the 33,000 the plan gives.

**What it costs in behaviour.** New work may wait a minute to be seen where it waited
five or ten seconds: a position that falls below maintenance when a mark moves is
liquidated in the same pass that moved the mark, as before, but a position another party
opened past our service is seen within a minute and not within ten seconds. A fill is
told to the house's maker within a minute. A payment into a pool or the fund by a plain
transfer of tokens names neither program, and is seen within the hour, or at the next
transaction that does.

Three of these came from Triton's published advice for RPC users, read on 24 November
2026: name the newest slot seen in every reading, send the same signed bytes again and
never sign again before the blockhash has run out, and ask for many statuses in one
request. Triton's advice to trim account data and compress it lowers a bill counted by
bandwidth, which Helius's is not. Its advice to stream and not ask is not built
(`docs/perps_services.md`, section 10).

Tried: against an RPC that a test scripts, a reading names the newest slot seen and is
asked again of a node that is behind, three transactions sent in a row are waited for
with one request, a transaction not confirmed is sent again as the same bytes, and one
whose blockhash has run out is looked for once more and given up. On the local SVM, a
keeper on an unchanged chain asks the one question and reads
nothing, reads once after a trade, leaves a refused liquidation for five minutes and then
tries it again, and reads whole within the hour. The link, the fund step and the relayer
are held to what each asks in the same way. On a local validator, each program as its own
process, with the client that waits by status. On a localnet with the pool, the ring's
keeper on an unchanged chain asks its two questions and nothing of the indexer.

Not tried: any of it against Helius or devnet. How long devnet takes to confirm, and so
what a transaction costs, is an estimate.

### 19.6 What is still open

- `k`, the fund's target as a multiple of the maintenance margin of everything open,
  which the example has at 1, and over what time the fund is to double (section 19.1).
- Which RPC the first ring is given while it runs (section 19.3).
- The report of section 19.2, which is what would show the platform profitable in testing.
- Still open from section 18.6: which reading of "variable above the target" he meant,
  whether the starting margins of section 18.1 are his, and the deploy of the pricing
  step that the limits of 5 at 1D and 8.7 at 3D wait for.

## 20. A maker's pool opened to depositors

On 25 November 2026 Ben approved the venue specification and its risk vault, in these words:
"yes to the venue spec and the vault". The vault is section 5 of `docs/venue_spec.md` on
`claude/devnet`. As first written it said a share's value is worked out "from accounts that
are already public". That could not be done: the sum it needs is over every market of a maker,
840 of them for the house on devnet, and no account held it. Three options were put to him the
same day, and he chose each:

- **How the program keeps the total:** "Grow the maker's account". The maker's account grows
  from 80 to 136 bytes when it opens a vault, to keep the exact running total. The
  instructions that already write that account keep it current. No other account changes,
  and no instruction takes a new account. This is his approval to change that one account's
  layout, and nothing wider.
- **Funding not yet settled:** "Yes, add it". A share's value carries the funding traders have
  not yet settled, so it does not step at a roll.
- **A stale mark:** "Yes, request then claim". A deposit and a withdrawal are each a request
  and, a set time later, a claim at the value then.

Sections 20.1 to 20.12 are the rules as built. Section 20.13 lists the points Ben should see
before this goes to devnet. Nothing of sections 4 to 19 changes: the fill rule, margin,
liquidation, funding, the insurance fund and the rule for a pool that falls short read the same
pool, and depositors stand where the maker stood.

### 20.1 State

New accounts, each at a program-derived address:

| Account | Seeds | Bytes | Fields |
| --- | --- | --- | --- |
| Vault | `vault`, maker | 240 | deposits open, a list kept, started, the shares in issue, the wait, up to four tiers |
| Tier, inside the vault | | 40 each | the most it takes, the depositor's share of a gain, the lockup, what it holds, what waits to come in |
| Receipt | `receipt`, maker, depositor, tier | 128 | the tier, the shares, what they cost, when they unlock, a request that waits and when it may be claimed |
| Depositor | `depositor`, maker, depositor | 72 | whether the platform has the depositor on the maker's list |
| Vault bounds | `vault_bounds` | 48 | the least wait, the most of a gain a tier may leave its depositor, the longest lockup, whether every vault keeps a list |
| Waiting | `waiting`, maker | a token account | deposits between their request and their claim, held by the maker's account |

A receipt in tier 255 is the maker's own.

**The maker's account, grown.** `open_vault` grows it from 80 bytes to 136, at the maker's
cost. Bytes 0 to 79 are as they were. The new bytes are:

| Bytes | Field |
| --- | --- |
| 80 to 95 | what the maker's traders are up at the marks, funding included, signed, raw money times `VALUE_ONE` (16 bytes, exact) |
| 96 to 127 | the address of the last maker market counted, all ones once every market is |
| 128 to 131 | how many of the maker's markets are counted |
| 132 | the pool has shares in issue |
| 133 to 135 | free |

A maker with no vault keeps its 80 bytes. The program, the ring's program, the ring's client
and the services read both sizes. The five free bytes of the 80 (byte 7 and bytes 52 to 55)
are left free, and so are the free bytes of the terms and the position, which the daily fee on
open interest will need.

**New instructions:**

| | Instruction | Who | What it does |
| --- | --- | --- | --- |
| 25 | `set_vault_bounds` | the platform | sets the bounds every vault is held to |
| 26 | `open_vault` | an admitted maker | grows its account, makes the vault, the waiting account and its own receipt. Takes no deposit |
| 27 | `set_tiers` | the maker | sets the tiers, the wait and the list inside the bounds, and opens or closes deposits |
| 28 | `admit_depositor` | the platform | puts a depositor on a maker's list, or takes them off it |
| 29 | `deposit(tier, amount)` | a depositor | asks to buy shares: the money moves to the waiting account |
| 30 | `withdraw(shares)` | the holder | asks to sell shares back, after the lockup |
| 31 | `claim` | anyone | carries out the request that waits on a receipt, once the wait is over |
| 32 | `count_markets` | the maker | brings the markets it had into its running total, once |

The approved text has `withdraw(receipt, shares)`: the receipt is the account the instruction
names, so its data is the shares alone.

### 20.2 What a share is worth

```
ahead  = Σ over every position against the maker:
           lots × ((mark − entry) − (funding index now − funding index at entry)) × point value
value  = what the pool holds − ahead / VALUE_ONE
share  = value / shares in issue
```

The sum is signed: traders who are down add to the value. It is the approved formula with one
term added, Ben's second answer: the funding a position has not yet settled. Without it, at a
roll the mark moves by the roll and the share's value stepped by the maker's net position
times the roll, though funding had charged it. With it, the two cancel. The funding index
holds the whole day's rate, roll and skew, so both are in. A ring member's position is in the
sum like any other, at the entry the ring names.

**How it is kept.** `ahead` is kept exact, before any rounding, in the maker's grown account.
Each instruction that changes a part of it moves it by that change:

- `trade`, `liquidate`, `reduce_maker`, `trade_ring`, `close_ring`, `liquidate_ring` and
  `reduce_ring`, by the position after it less the position before, at the mark and the
  funding index then;
- `publish_terms` and `update_mark`, by each maker's traders' net lots times the move of the
  mark less the move of the funding index.

The sum is linear in each position, so the total never drifts from the sum of its parts. The
SVM tests hold it to the sum over every position after trades, marks, rolls with skew funding
and liquidations.

**Counting what was there before.** A maker that opens a vault already has markets: the house
has 840 on devnet. `count_markets` takes them in the order of their addresses, each with its
terms and every position open in it. The program checks that the positions given are all of
them: their longs, shorts and basis must equal what the market holds. A market behind the last
one counted is in the total and moves it. One ahead of it is not, and is added whole when the
count reaches it. A market opened after the vault is in at once, with nothing open. Deposits
cannot open until every market is counted. On devnet that is about 30 transactions for the
house, since most markets are flat and about 30 fit a transaction. `--restart` begins the
count again while no share is in issue.

A market where a member of the ring holds a position cannot be counted, since the ring's
positions are notes the program cannot read: its count waits for that position to close. No
ring runs on the perps program on devnet yet.

### 20.3 Opening a vault, and the maker's own shares

1. `open_vault`: the maker's account grows, the vault, its waiting account and the maker's own
   receipt are made, all holding nothing. The pool is still the maker's alone.
2. `count_markets`, as often as it takes.
3. `set_tiers` with deposits open. The first time, the pool as it stands becomes the maker's
   shares: **one share for each unit of test USDC the pool is worth**, so a share starts at
   one. Shares are counted in millionths, as money is. The pool's value then is its balance
   less `ahead`, rounded against the maker.

From then on the pool is not the maker's alone. `withdraw_pool` is refused (`PoolShared`), and
the maker takes money out as anyone does, by selling its shares back. Its own receipt has no
cap, no lockup, and keeps the whole of a gain.

A pool worth nothing or less cannot be opened (`VaultEmpty`).

### 20.4 A deposit

**The request.** `deposit(tier, amount)` is refused when deposits are closed, the maker is not
admitted, the vault keeps a list and the depositor is not on it, the tier does not exist, or
what the tier holds and what waits to come in, with this, would pass its cap. A request
already waiting on the receipt is refused. The money moves to the waiting account at once.

**The claim**, no sooner than the vault's wait after the request. The shares are

```
shares = floor(amount × shares in issue / value)
```

with the value rounded up, against the one buying. With no share in issue, a share costs one
unit, unless the pool is under water. The money joins the pool, the receipt's cost rises by the
amount, and the receipt unlocks the tier's lockup after the claim, never sooner than it already
did.

The deposit comes back whole instead, and buys nothing, when at the claim deposits are closed,
the maker or the depositor is no longer admitted, the tier has no room, a share is worth
nothing or less, or the amount would buy no share.

### 20.5 A withdrawal

**The request.** `withdraw(shares)` is refused while the receipt is locked, when it holds fewer
shares, or when a request already waits on it.

**The claim**, no sooner than the wait after the request:

```
paid        = floor(shares × value / shares in issue)          value rounded down
cost out    = what the receipt cost × shares / its shares      rounded down, the whole for all
gain        = paid − cost out
to treasury = ceil(gain × (1 − the tier's share))              when the gain is above nothing
to holder   = paid − to treasury
```

A loss is the holder's whole, and the treasury takes nothing. The treasury is the one the taker
fee goes to.

The claim is refused, and the request goes on waiting, while a share is worth nothing or less,
and while paying it would leave the pool with less than `required` (section 4.6). Anyone may
send it again later: the keeper does every five minutes. A request whose shares would pay
nothing at all is dropped, and the shares stay.

The receipt keeps what its shares cost in all, which is the value of a share when they were
bought times the shares. Two deposits into one receipt have an average cost.

### 20.6 Rounding

Always against the one who acts.

| Where | Rounds | Against |
| --- | --- | --- |
| The pool's value for a buyer | up: what traders are up rounds down | the buyer |
| Shares bought | down | the buyer |
| The pool's value for a seller | down: what traders are up rounds up | the seller |
| What shares sold pay | down | the seller |
| A part of a receipt's cost | down: the gain is larger | the seller |
| The protocol's share of a gain | up | the seller |
| The maker's shares at opening | down: what traders are up rounds up | the maker |

### 20.7 A share worth nothing or less

When the pool's value is at or below zero no share is bought and none is sold back: deposits
come back at their claim, and withdrawals wait. The pool is still bound by sections 4.6 and
4.7: its winners are paid first, then the insurance fund, then they share what is left. A
depositor's shares are worth nothing until the pool is worth something again.

### 20.8 The wait, against a stale mark

A mark follows the news. On the host, a new forecast run takes about 19 minutes to reprice
(about 5 with the kept fits, not deployed), the publisher's terms about 3 minutes to land, the
house's update about 2, and a keeper that found nothing to do looks again within a minute.
Someone who sees the price file before the marks follow it could buy shares before the pool
loses, or sell before it does, if a deposit or a withdrawal were priced when it was asked for.

So each is a request and a later claim at the value then. The wait is a number the platform
bounds (`min_wait`) and the maker sets (`set_tiers`). **Proposed: one hour**, which covers the
whole lag above more than twice. A shorter wait would do once the kept fits are deployed and
measured. A request cannot be taken back.

### 20.9 When the platform takes the maker's admission away

The maker's curve only reduces, as before (section 5). Its vault:

- takes no deposit: a request is refused, and one already waiting comes back whole at its
  claim;
- ends every lockup: a holder may ask to sell at once;
- still pays only while the pool keeps `required`.

A depositor taken off a list buys nothing more, and keeps and may sell the shares they hold.

### 20.10 The platform's bounds and the maker's tiers

The platform sets the least wait, the most of a gain a tier may leave its depositor, the
longest lockup, and whether every vault keeps a list. A maker sets up to four tiers inside
them. A tier that holds deposits, or waits for one, keeps its share and its lockup and cannot
be dropped; its cap may change. New bounds bind a tier's terms when they are next set.

### 20.11 Defaults, in config

`program/services/vault.example.json`, which `perps-setup` reads. None is a constant of the
program.

| Number | Default |
| --- | --- |
| The genesis tier | the first 25,000,000 test USDC, 85% of a gain to the depositor, locked 182 days |
| The wait | 3,600 seconds |
| The platform's least wait | 3,600 seconds |
| The most of a gain a tier may leave its depositor | all of it |
| The longest lockup | 730 days |
| A list required | no |

### 20.12 As built and tested

- **The rules,** three times. `wat/collateral.py` has `ahead`, `ahead_moved`, `pool_value`,
  `vault_open`, `vault_deposit`, `vault_withdraw`, `unlock_after` and `locked`, and
  `python -m wat collateral` writes 879 cases, 332 more than before, the 547 there were unchanged.
  `program/core/src/collateral.rs` gives the same result for every case. On the SVM, every
  deposit case and every withdrawal case a vault can be staged for is carried out by a request
  and its claim, 53 and 36 of them, and compared with what the chain then holds.
- **The program,** `program/collateral/src/vault.rs`, with the running total in
  `processor.rs`. Its SVM tests (`collateral-tests/tests/vault.rs`) cover the grown account and
  the accounts left as they were, the count and every way to leave a position out of it, the
  total against the sum over positions through trades, marks, rolls with skew funding and
  liquidations, a roll that leaves a share where it was, a deposit, a gain split 85 to 15, a
  loss, a withdrawal refused before the lockup and one refused under `required`, tiers, bounds,
  the list, a claim paid only to its own depositor, and admission taken away. All the earlier
  tests pass on the program as rebuilt.
- **The services.** `perps-setup` has `vault-bounds`, `open-vault`, `count-markets`,
  `set-tiers`, `admit-depositor`, `withdraw-shares` and `claim`, and `show` prints each vault.
  The keeper claims every request whose wait is over, at the cluster's time, and reads the
  chain again when the next comes due. The relayer answers `GET vault`, `GET vault/receipts`,
  `POST vault/prepare` and `POST vault/claim` (`relayer/vault.rs`), and keeps a record of a
  share's value with `--vault-record`.
- **The page,** `site/perps/vault/`.
- **On a local validator** (`services/tests/localnet.rs`, which `PERPS_DEMO=vault run-demo.sh` runs and then
  leaves up): the set-up tool opens and counts the house's vault, a depositor pays in through
  the relayer and takes shares, trades by another move the share, a withdrawal is refused
  before the lockup and again while the pool must keep what it holds, and after the trader
  closes it is paid with the gain split 85 to 15.

Not built: the backtest. The page shows one from a file `backtest.json` beside it, labelled
and apart from the live record, and says none is published until there is one. Nothing writes
that file yet.

### 20.13 Points for Ben before devnet

1. **The maker's own shares pay the protocol nothing of a gain.** They are the maker's money.
   If the protocol should take its share of the house's gains too, the maker's tier takes a
   share like any other.
2. **The wait of one hour** (section 20.8).
3. **No list is required** on the devnet test, so a visitor's own test key can deposit. The
   brief says qualified LPs: for anything past test tokens the bounds would require a list.
4. **Money paid into a pool once it has shares** is a gift to every holder. `fund_pool` still
   takes it from anyone.
5. **A deposit into a receipt that holds shares locks the whole receipt again,** from the
   claim, for the tier's lockup.
6. **A request cannot be taken back.** A withdrawal that the pool cannot pay waits until it
   can, however long.
7. **The record of a share's value is the relayer's,** read from the chain at most every ten
   minutes and kept in a file on the host. The chain keeps no history of it.
8. **The protocol's share of a gain goes to the treasury,** beside the taker fee. The fee
   ledger's session should count it as a stream of its own: each claim logs it under `sold`.
9. **The program upgrade on devnet** changes no account that exists there, and no position
   moves. The grown account is made by `open_vault` only.

## 21. A maker's quoting key

Ben approved this on 26 November 2026: "add the quoting key for the TEE". It changes contract
two of `docs/maker_stack_spec.md` by adding to it. Nothing that was there changes.

### 21.1 Why

A maker's key does everything for its maker: it funds and withdraws the pool, opens markets,
runs the vault, and publishes the curves. A desk that runs its model in a trusted execution
environment (a TEE, a confidential machine whose memory its operator cannot read) wants the
key that publishes to live inside it, and the key that moves money to stay in its custody.
With one key for both, a fault in the TEE or its code could empty the pool.

### 21.2 State

A quoter account, one for each maker that names one, at the address of `["quoter", maker]`:
the kind (10), the layout version, the bump, the maker's key at byte 8 and the quoting key at
byte 40, 72 bytes in all. All zeros at 40 is no quoting key. The maker's own account is not
changed, so every service that reads a maker's account reads it as before, and a service
that has not been deployed with this change passes over the new kind.

### 21.3 Instructions

| Number | Name | Signed by | Accounts |
| --- | --- | --- | --- |
| 33 | `SetQuoter` (quoter, 32 bytes) | the maker's key, which pays for the account the first time | the maker's key, its maker account, the quoter account, the system program |
| 34 | `PublishQuoted` (as `PublishUpdate`) | the quoting key | the quoting key, the quoter account, the maker account, then each market as `PublishUpdate` |
| 35 | `SetPausedQuoted` (as `SetPaused`) | the quoting key | the quoting key, the quoter account, the maker account, the market |

- `SetQuoter` with all zeros takes the key away at once. A maker cannot name its own key.
- `PublishQuoted` and `SetPausedQuoted` do exactly what `PublishUpdate` and `SetPaused` do, under
  the maker's sequence, once the program has found that the quoter account is the maker's,
  that it names a key, and that this key signed.
- No other instruction accepts the quoting key. Funding and withdrawing the pool, opening a
  market, the vault, admission and naming a quoter all still need the maker's own key.

### 21.4 What a quoting key can do at worst

It can publish any curve the fill rule accepts and pause or resume the maker's markets. So
it can quote badly: a wrong fair value or a narrow spread loses the maker money to traders,
within what the maker's settings already bound: the most inventory in each market, the most
new exposure in a slot, and a pool that only its own key can take money from. A maker that
sees this takes the key away with one transaction, and pauses its markets with its own key.
A curve with `stale_after_slots` set stops adding exposure when the quoting key goes quiet.

### 21.5 Attestation

The program does not read a TEE's attestation. A desk, or the platform if Ben requires it,
checks the attestation off the chain before the maker names the key: that the key was made
inside a machine running the expected program. Verifying it on the chain waits until a way
to do so on Solana has been checked.

### 21.6 As built and tested

- `program/collateral`: the quoter account, the three instructions and their checks.
- `program/services`: `Program::set_quoter`, `publish_quoted` and `set_paused_quoted`; the
  snapshot reads quoter accounts; `link::publish_as` publishes as a quoting key and refuses to
  open a market that way; `perps-desk set-quoter`, and `--for-maker` on `publish`, `pause` and
  `resume`.
- `program/services/tests/desk.rs`, on the program's SBF build: a key not yet named speaks for
  no one; the maker cannot name itself; the named key publishes under the maker's next
  sequence, pauses and resumes; it cannot open a market, act for another maker, withdraw the
  pool or name a quoter; once taken away it can do nothing, and the maker's own key still
  publishes.
- The build is 302,400 bytes, where the program on devnet has room for 296,616. The upgrade
  grows the program's account first (`docs/perps_devnet.md`, section 14).
