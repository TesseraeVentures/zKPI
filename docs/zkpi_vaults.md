# zKPI vaults: `program/vaults`

Version 0.1, 29 November 2026. Built from section 6 of `docs/zkpi_stage2.md`, which Ben asked
to have built, and tested on this machine. Nothing is deployed, nothing was sent to any chain
and no key was made. Section 10 says where the build differs from that section and what it
had to decide, and section 11 lists what is Ben's.

Everything here is for a test on Solana devnet with test tokens that are worth nothing.

## 1. In short

- **A vault holds test USDC and runs one published rule** on the perps program with
  collateral (`program/collateral`). It has no manager and no key over its money. The
  platform fixes its rule, its markets and its cap when it makes the vault. After that every
  instruction that moves the vault's money is open to anyone and does only what the rule
  gives.
- **Money comes in and goes out once a settlement epoch.** A depositor asks, and waits.
  `Settle` values the vault once, from its cash and its positions at each market's index, and
  fixes the numbers every request is dealt at. `Pay` then deals one holding.
- **Two rules are built,** both on perps: the yield lock, short one market at 1x, and the
  basket, long up to three markets in equal parts at 1x in all.
- **The perps program is not changed.** An address the vault program derives is a trader
  there as it is (section 2).
- **Positions here are public.** A vault hides nothing: anyone reads who holds what.
- **Not built:** sealed shares, a fee, the two rules on options, more makers than one, and
  any real deposit (section 9).

## 2. What the first step found

The question was whether an address derived by another program can be a trader in the perps
program with collateral as that program is: deposit collateral, open a position by `Trade`
against a maker's curve and close it, signing through a cross-program call, and pay whatever
rent the perps program asks of a trader.

It can. Nothing in `program/collateral` has to change, and nothing in it was changed.
`a_derived_address_trades_on_the_perps_program` in `program/vaults-tests` runs both
programs' SBF builds on a local SVM and shows each part:

| What the perps program asks of a trader | How a derived address meets it |
| --- | --- |
| `Trade` checks that the trader signed | the vault program calls `Trade` with the authority's seeds, and the address arrives as a signer |
| the trader's tokens are a token account whose tokens the trader holds | the vault's cash is a token account held by the authority |
| the trader pays the rent of a first position's account, as the payer of a system `CreateAccount` | the authority is an address with no data, owned by the system program, which `Create` gives the lamports for: the rent of one position for each market, and its own. The system program takes it as a payer because its signature carries through both calls |
| the initial margin and the taker fee leave the trader's tokens on the trader's signature | the same signature |
| `AddMargin` and `RemoveMargin` check the trader's signature | the same |

After the first trade the position's account is the perps program's, holds exactly its rent,
and names the authority as its trader. The authority is left with exactly the rent of an
address with no data. The deepest call is three programs down (vault, perps, token or
system), inside the four the runtime allows. A rebalance that opens a position and puts its
margin right used between 56,000 and 74,000 compute units over the runs, and one of three
calls into the perps program between 75,000 and 90,000, of the 200,000 a transaction has by
default. The count moves with the test's random program addresses, since finding an
address's bump costs more for some than for others.

One thing about the perps program matters to a vault and is not a fault of it. The program
pays a trader into any token account the trader holds, and whoever liquidates a position, or
closes a winner against a maker whose pool is short, names that account. For a vault it
should be the cash. `Collect` (section 4) moves into the cash what was paid into any other
account of the authority's, so such a payment cannot be stranded.

## 3. Accounts

Each is a program-derived address of the vault program. An account of the program opens with
its kind (byte 0), its layout version (byte 1, now 1) and the bump of its address (byte 2).
Integers are little-endian. Money is raw test USDC, six decimals. A size is thousandths of a
lot, signed from the vault's side.

| Account | Seeds | Holds |
| --- | --- | --- |
| Config | `["config"]` | the platform's key and the perps program vaults trade on |
| Vault | `["vault", number (2)]` | the rule, its markets and their targets, the cap, the period, the shares in issue, the last settlement, what waits to come in and to go out |
| Authority | `["authority", vault (32)]` | an address with no data: it holds the vault's tokens and is its trader in the perps program |
| Cash | `["cash", vault (32)]` | a token account held by the authority: the vault's test USDC that is not margin |
| Waiting | `["waiting", vault (32)]` | a token account held by the authority: deposits asked for and not yet dealt |
| Holding | `["holding", vault (32), owner (32)]` | one depositor's shares, the deposit they wait with, the shares they have marked to be paid out |

### 3.1 Config, 72 bytes, kind 1

| Bytes | Holds |
| --- | --- |
| 8 to 39 | the platform's key |
| 40 to 71 | the perps program |

### 3.2 Vault, 776 bytes, kind 2

| Bytes | Holds |
| --- | --- |
| 3, 4, 5 | the bumps of the authority, the cash and the waiting account |
| 6 | the rule: 1 the yield lock, 2 the basket. 3 and 4 are kept for the rules on options |
| 7 | how many markets the rule trades, 1 to 3 |
| 8 to 9 | the vault's number |
| 16 to 47 | the perps program |
| 48 to 79 | the mint |
| 80 to 111 | the mint's token program |
| 112 to 143 | the maker whose curve the vault trades |
| 144 | the cap (8) |
| 152 | the settlement period, in seconds (8) |
| 160 | the oldest terms a market is valued from, in slots, or zero for any (8) |
| 168 | the least deposit a holding may wait with (8) |
| 176 | the shares in issue (8) |
| 184 | what a share was worth at the last settlement, in millionths of a raw unit (8). It is for a page to show. No deal is priced from it |
| 192 | the epoch of the last settlement (8, signed) |
| 200 | how many settlements there have been (8) |
| 208 | the deposits that wait, in all (8) |
| 216 | the shares marked to be paid out, in all (8) |
| 224 | what the last settlement set aside for the shares it burned and has not paid yet (8) |
| 232, 236 | how many holdings have a request (4), and how many of those the last settlement dealt and `Pay` has not (4) |
| 240 to 287 | the last settlement's numbers: the value, the shares in issue, the deposits waiting, the deposits taken, the shares asked back, the shares burned (6 x 8) |
| 288 | the value once that settlement's requests were counted (8) |
| 296 to 359 | eight numbers kept for a rule that needs some. Zero |
| 360 to 623 | three markets, 88 bytes each: number (2), tenor in days (2), four unused, the address of its terms in the perps program (32), the address of the vault's position there (32), the target (8, signed), eight unused |
| 624 to 751 | four addresses kept for the rules on options. Zero |
| 752 to 775 | unused, zero |

The room at 296 and at 624 is what lets two more rules be added without moving an account
(section 9.2). A test holds that no field lies in it and that it is written as zero.

### 3.3 Holding, 128 bytes, kind 3

| Bytes | Holds |
| --- | --- |
| 8 to 39 | the vault |
| 40 to 71 | the owner |
| 72 | the shares (8) |
| 80 | the deposit that waits (8) |
| 88 | the shares marked to be paid out, never more than the shares (8) |
| 96 | the settlement that deals what waits here, counted from one, or zero with no request (8) |
| 104 to 127 | unused, zero |

## 4. Instructions

The first byte of the data says which. `s` is a signer and `w` a writable account.

| Byte | Name | Data after it | Signed by | Accounts, in order |
| --- | --- | --- | --- | --- |
| 0 | `Initialize` | platform (32), perps program (32) | the program's upgrade authority | upgrade authority (s, w), config (w), the program's ProgramData, system program |
| 1 | `Create` | number (2), rule (1), cap (8), period in seconds (8), oldest terms in slots (8), least deposit (8), maker (32), count (1), then per market: number (2), days (2) | the platform | platform (s, w), config, vault (w), authority (w), cash (w), waiting (w), mint, token program, system program, the perps program's config, the maker's account there, then each market's terms there |
| 2 | `AskDeposit` | amount (8) | the depositor | depositor (s, w), vault (w), holding (w), the depositor's tokens (w), waiting (w), token program, system program |
| 3 | `CancelDeposit` | none | the depositor | depositor (s), vault (w), holding (w), authority, waiting (w), the depositor's tokens (w), token program |
| 4 | `AskWithdraw` | shares (8) | the depositor | depositor (s), vault (w), holding (w) |
| 5 | `Settle` | none | no one | vault (w), cash, then for each market its terms and the vault's position |
| 6 | `Rebalance` | the market's place in the vault, from 0 (1), side (1: 0 buy, 1 sell), lots (8) | no one | vault (w), authority (w), cash (w), the perps program, its config, the market's terms (w), the maker (w), the maker market (w), the vault's position (w), the maker's pool (w), its margin vault (w), the insurance fund (w), the treasury (w), token program, system program, the maker's tag on the authority, its limits in the market (w) |
| 7 | `Pay` | none | no one | vault (w), holding (w), authority, cash (w), waiting (w), the owner's tokens (w), token program |
| 8 | `Collect` | none | no one | vault, authority, cash (w), a token account the authority holds (w), token program |

What each does:

- **`Initialize`** names the platform and the perps program, once. Only the program's
  upgrade authority may, as its ProgramData holds it, so no one can take a program that is
  deployed and not yet initialized.
- **`Create`** makes a vault with its rule, its markets, its cap, its period, the oldest
  terms it takes and its least deposit. It reads the mint and the token program from the
  perps program's config, checks that the maker is one that program has admitted and that
  each market's terms are the ones that program made, and works out where the vault's
  position in each market will be. It makes the cash and the waiting account, and gives the
  authority the lamports for the rent of one position a market and for itself. The vault may
  settle once in the epoch it is made in.
- **`AskDeposit`** moves test USDC from the depositor into the waiting account. A first
  deposit makes the holding, at the depositor's cost. More may be added before the
  settlement. What waits may not be below the vault's least deposit.
- **`CancelDeposit`** sends the whole deposit that waits back to its owner, before a
  settlement deals it.
- **`AskWithdraw`** sets the shares marked to be paid out at the next settlement, in place
  of any marked before. None takes the mark away. The shares stay the depositor's, and share
  in what the vault makes or loses, until a settlement burns them.
- **`Settle`** is accepted once in a settlement epoch, and only when every request of the
  settlement before has been paid. It values the vault, deals the shares asked back through
  the gate and the deposits under the cap (section 5), keeps the six numbers of the
  settlement, and sets each market's target. It moves no token and reads no holding.
- **`Pay`** deals one holding from the last settlement's numbers: the deposit it took moves
  from the waiting account to the cash and its shares are written to the holding, what it
  did not take goes back to the owner, the shares it burned leave the holding and their
  money goes from the cash to the owner. What is still marked waits for the next
  settlement. The owner's tokens are a token account of the mint that the owner holds.
- **`Rebalance`** trades the vault toward its rule's target in one market and keeps the
  position's margin at 1x (section 6).
- **`Collect`** moves into the cash what another token account of the authority's holds:
  all of it, or from the waiting account what is there beyond the deposits that wait
  (section 2).

A holding that a settlement has dealt and `Pay` has not paid yet cannot ask, cancel or mark
until it is paid.

Refusals are custom errors from 800: 800 `BadInstruction`, 801 `BadAccount`, 802
`NotUpgradeAuthority`, 803 `NotPlatform`, 804 `BadTerms`, 805 `BadAmount`, 806
`AlreadySettled`, 807 `Unsettled`, 808 `NothingDue`, 809 `NothingWaiting`, 810 `NotTheRule`,
811 `NothingToDo`, 812 `CashShort`, 813 `NoIndex`, 814 `StaleIndex`, 815 `BadMarket`, 816
`TooSmall`, 817 `Overflow`. A refusal by the perps program inside a rebalance comes back as
that program's own code: a fill more than a hundredth from the index is its `LimitPrice`.

Each instruction logs an event under its name: `init`, `vault`, `asked`, `cancelled`,
`marked`, `settled`, `rebalanced`, `paid` and `collected`.

## 5. A settlement

The rules are `program/core/src/vault.rs`, in whole numbers, with no chain in them.

**The epoch.** A settlement epoch is a whole number of the vault's periods since 1970 on the
cluster's clock. With a period of a week an epoch runs from Thursday 00:00 UTC. A vault
settles once in each.

**The value.** The vault's cash, plus for each market what its position holds at the index:
its margin and what it has made there, funding included, and never less than nothing, since
a position loses no more than its margin. The deposits that wait are not in it.

**Withdrawals, through the gate.** Of the shares marked to be paid out:

    worth = marked * value / shares in issue, rounded down
    most  = value / 4, rounded down

    worth <= most:  all of them are burned, and worth is set aside
    worth >  most:  burned = most * shares in issue / value, rounded down
                    set aside = burned * value / shares in issue, rounded down

So one settlement pays out at most a quarter of the vault's value. Each holding is dealt
`its marked shares * burned / marked` shares, rounded down, and paid `those * value / shares
in issue`, rounded down, and never more than is left of what was set aside. The rest of what
it marked waits for the next settlement.

**Deposits, under the cap.** After the withdrawals:

    room  = cap - (value - set aside), or nothing if that is below nothing
    taken = the smaller of what waits and the room

Each holding has `its deposit * taken / what waits` taken, rounded down, and the rest sent
back. What is taken mints `taken * shares in issue / value` shares, rounded down. A vault
with no shares mints one share a raw unit. A part too small to mint one share goes back
whole. A vault whose value is above its cap, because of what it has made, takes no deposit
and loses nothing by it. A vault with shares and no value takes none.

**An example,** from the tests. A vault worth 600 with 800 million shares, of which 600
million are marked: they are worth 450 and a quarter of 600 is 150, so 200 million shares
are burned for 150, at 0.75 a share, and 400 million stay marked. The holder who stayed
still holds 0.75 a share.

**Rounding.** Every division rounds against the one who is dealing, so neither a deposit nor
a withdrawal lowers the value of a share for the holders who remain. What rounding leaves of
the money set aside, once every holding is paid, is the vault's.

**Why `Pay` is apart from `Settle`.** One instruction cannot read every holding. So `Settle`
fixes the numbers and each holding is dealt from them, exactly, by `Pay`. The vault keeps
one settlement's numbers, so the next settlement waits until every holding with a request
has been paid. `Pay` needs no signature, so a keeper pays them all.

## 6. The rules

### 6.1 The yield lock, rule 1

Short one market for as many lots as the vault's value buys at 1x:

    target = -(value * 1,000,000,000 / (index * point value)), rounded toward nothing,
             in thousandths of a lot

The value is worked out again at every rebalance, from the vault's free cash and what its
position holds at the index. So the target follows the value and the index between
settlements. On the zKPI instance the market is SOL-APY-PERP.

With an index of 100 and a point value of one test USDC, 800 buys 8 lots. If the index goes
to 125 the short has lost 200, the vault is worth 600, and the target is 4.8 lots.

### 6.2 The basket, rule 2

Long one to three named markets, each for the lots that an equal part of the vault's value
buys at 1x:

    target = ((value / markets) * 1,000,000,000 / (index * point value)), rounded down

The targets are set at a settlement, from the value once that settlement's requests are
counted, and stand until the next one. Between settlements the weights drift with the
indices and the rule gives no trade. The Solana Fundamentals Index is this rule with one
market, FUND-IDX-PERP, or with three.

With 900 in three markets at 100, 50 and 150, the targets are 3, 6 and 2 lots. If the first
goes to 120 and the second to 40, the vault is still worth 900, and the next settlement sets
2.5, 7.5 and 2 lots.

A target stands while the indices move, so it is followed only as far as the vault can pay.
A position is never added to past the lots that its own equity at the index and the vault's
free cash buy at 1x. With the targets above, if the first index is at 150 when the vault
first buys, its 3 lots cost 450, the second's 6 cost 300, and 150 is left for the third: one
lot, and not the two of its target. So a basket never buys more in all than it is worth. A
position at or past its target is brought back to it whatever the cash. This means a market
that is to be sold down is rebalanced before one that is to be bought with what the sale
frees.

### 6.3 A rebalance

`Rebalance` names one of the vault's markets, a side and a number of lots.

1. **The trade.** The target is the rule's: for the yield lock worked out now, for the
   basket the settlement's, as far as the vault can pay (section 6.2). The lots must be on
   the side that carries the position toward the target, and no more than the gap. Anything
   else is `NotTheRule`. A position is never carried through nothing to the other side.
   Whoever sends it chooses how much of the gap to trade, so a large gap can be traded in
   steps the maker's curve fills.
2. **The limit.** The vault calls the perps program's `Trade` with a limit price: the index
   plus a hundredth of it for a buy, the index less a hundredth for a sale. That program
   refuses a fill whose average price is beyond the limit, so a rebalance fills within 1% of
   the index or not at all.
3. **The cash for it.** A trade that adds to the position posts its initial margin from the
   cash, and every trade pays the taker fee from it. A vault at 1x keeps its money in its
   margin, so when the cash is short of that, the vault takes the shortfall out of the
   margin first (`RemoveMargin`).
4. **The check after.** The position must have moved toward the target and not past it.
5. **The margin.** Then the position is brought to 1x: what it holds at the index is raised
   to what it is worth there, from the vault's free cash, as far as the cash goes
   (`AddMargin`). The free cash is the cash less what the last settlement set aside. When
   the cash is short of what is set aside, the margin gives up the shortfall instead, so
   withdrawals can be paid. Margin above 1x stays where it is.

With no lots a rebalance trades nothing and only does step 5. A rebalance that would move
nothing is `NothingToDo`.

At 1x the vault's margin is its whole value, so a position is liquidated only if the index
moves by about the vault's whole value. For the yield lock: a short opened at an index `I`
with its worth as margin holds `2 * I - I'` a unit when the index is at `I'`. With a
maintenance margin of 5% of a lot's worth, as the zKPI numbers file has it, it stays open
while `I'` is below 1.905 times `I`. The staking return's collar is 4.1 to 7.2, and 7.2 is
1.756 times 4.1. A test opens the short at the floor, moves the index to the cap, and shows
the keeper's liquidation refused, with 10 of 41 left.

## 7. Where the index is read

The index of a market is the reference fair value in its terms account in the perps
program: `TermsAccount::published.reference_fair`, the eight bytes at 120 of that account.
It is the number the platform last published for the market.

It is not the mark, which is in the same account at 152. The mark is the median of the
reference and each maker's own fair value, held to a largest move from the last mark. A
maker could lean on it, and a jump in the index reaches it late. The reference is the
platform's alone. A vault's value, its targets and the limit of its trades all come from the
reference, and the mark enters nowhere.

A vault checks three things of the terms it reads: that the account is at the address
`Create` stored, that the platform has published them, and that they were published no more
slots ago than the vault's own bound, if it has one. The vault's position is read at the
address `Create` worked out, so no one can put another account in its place to hide a
position from a valuation.

The perps program's own checks still use the mark where they always did: whether a position
may be added to, and how much margin may be taken out.

## 8. What is proved and what is tested

### 8.1 The rules, `program/core/src/vault.rs`

Sixteen unit tests, two of them random cases from a seeded generator, 20,000 each: random
settlements of a random vault dealt to every depositor, and random rebalances.

Ten Kani harnesses in `program/core/src/proofs.rs`, listed in
`docs/formal_verification.md`:

| Harness | What it proves |
| --- | --- |
| `a_deposit_never_lowers_the_value_of_a_share` | a deposit mints no more shares than it pays for, for every 64-bit input |
| `a_withdrawal_never_lowers_the_value_of_a_share` | a withdrawal pays no more than the shares it burns are worth, for every 64-bit input |
| `a_withdrawal_never_pays_less_than_nothing` | what a withdrawal pays is never below nothing, for every 64-bit input |
| `the_gate_pays_at_most_a_quarter` | one settlement sets aside at most a quarter of the value |
| `a_settlement_never_pays_out_more_than_the_vault_holds` | what is set aside is no more than the vault is worth, deposits never pass the cap, and one depositor is paid no more than is left of what was set aside |
| `a_deposit_is_taken_or_goes_back_and_none_of_it_is_lost` | what is taken and what goes back are exactly the deposit |
| `a_standing_target_is_followed_within_the_vaults_means` | a position is added to no further than the vault can pay at 1x |
| `a_rebalance_steps_toward_its_target_and_never_past_it` | a trade lands between the position and its target |
| `the_margin_takes_no_more_cash_than_is_free` | the margin never takes more than the free cash, and never passes 1x |
| `a_rebalance_trades_within_a_hundredth_of_the_index` | the limit is within 1% of the index |

The first two prove the rounding of each division, and the third the sign of what the second one pays. The step from the rounding to "the value
of a share never falls for the holders who remain" is the algebra Z3 already proves for the
tranche fund's units, lemmas 1 and 3 of `program/core/proofs/rounding.smt2`: the two rules
have the same shape. The gate's quarter and the bound on a payment are held by the rule
itself, which takes the smaller of what the division gives and the bound, so those proofs do
not rest on what a division returns. The random tests show the smaller-of never changes the
answer.

Section 12 has the results of each run.

### 8.2 The program, `program/vaults-tests`

Thirteen tests run the vault program's SBF build beside the perps program's on a local SVM.
After every step each one asserts that the tokens the vault holds, with its positions in the
perps program at their indices, are what its shares and its waiting requests are owed:

- the waiting account holds exactly the deposits that wait, holding by holding;
- the perps program's margin vault holds exactly the margins of the vault's positions;
- the cash and the positions at their indices, less what is set aside, are the value the
  test worked out by hand for that step;
- the vault's totals are the sums of its holdings;
- and no test token was made or lost anywhere, over every account of both programs.

| Test | What it covers |
| --- | --- |
| `a_derived_address_trades_on_the_perps_program` | section 2 |
| `a_yield_lock_from_its_first_deposits_to_a_gated_withdrawal` | a vault made, two deposits, a cancel, the first settlement, a second one refused in the same epoch, the short opened in two steps, the index moving, a settlement at 0.75 a share, a withdrawal through the gate with the rest carried over two more settlements, the mark taken off, the index moving back, and each refusal on the way |
| `a_gated_settlement_pays_each_withdrawal_in_proportion` | two holders asking for everything, twice |
| `the_cap_takes_deposits_in_proportion_and_sends_the_rest_back` | the cap, a vault at its cap, and a withdrawal making room |
| `a_basket_is_set_back_to_equal_weight_at_each_settlement` | rule 2 on three markets |
| `a_basket_buys_no_more_in_all_than_the_vault_is_worth` | a target followed only as far as the vault can pay |
| `a_rebalance_is_refused_more_than_a_hundredth_from_the_index` | a curve 2% from the index refused on each side, and one 0.5% from it filled |
| `a_rebalance_pays_the_taker_fee_out_of_the_margin_when_the_cash_is_gone` | a market with a fee, and a rebalance of three calls |
| `a_yield_lock_at_one_times_is_not_liquidated_inside_its_collar` | section 6.3's bound |
| `what_is_paid_into_another_account_of_the_authority_is_collected` | `Collect` |
| `only_the_platform_makes_a_vault_and_only_one_a_rule_could_have` | `Initialize` and `Create`: a stranger, the two rules that are not built, and every number a vault could not have |
| `a_vault_is_not_valued_from_terms_that_are_missing_or_old` | `NoIndex` and `StaleIndex` |
| `a_settlement_and_a_rebalance_take_only_the_vaults_own_accounts` | another address in place of each account |

The program's own crate has five tests of its data and its accounts' bytes.

## 9. What is left out

### 9.1 Not built

- **Sealed shares.** A holding names its owner and its shares in the clear. Sealing them
  needs the ring.
- **A fee.** A vault charges none. The perps program's taker fee is paid by the vault like
  any trader.
- **The two rules on options** (section 9.2).
- **Three makers.** A vault trades one maker's curve, the one `Create` names.
- **Any real deposit.** The program is for devnet and test tokens. The specification says
  pooling customers' money may be fund management, and that side is Ben's.
- **A vault of vaults, and closing a vault.** A vault cannot be wound up, and a holding's
  account is never closed.
- **The services.** No keeper sends `Settle`, `Rebalance`, `Pay` or `Collect` yet, no set-up
  tool makes a vault, and no page shows one. `program/services`, `deploy/zkpi` and
  `site/zkpi` are not changed. The deploy scripts do not deploy this program.

### 9.2 What the two rules on options will need

MEV Premium Harvest writes a call one strike above the index and a put one strike below each
week. Revenue Floor buys a 28-epoch put and the next as it settles, for at most 2% of the
vault's value each time. Both take a side of a slope in `program/kpi`
(`docs/zkpi_program.md`, part C), with the vault's authority as the taker. Neither is built.
The vault's account already has their room:

- the rule's byte takes 3 and 4, which `Create` refuses today;
- the eight numbers at 296 are for a rule's own settings: how many strikes from the index,
  the window in epochs, the most to spend on premium in hundredths of a percent;
- the four addresses at 624 are for the contract program, the index it reads, the contract
  the vault holds and the vault's stake in it.

What they need that is not there, each to be checked before it is built on, as section 2
was:

1. **`Enter` taken through a call.** The taker of a quote is the authority, which signs only
   through the vault program. `Enter` reads the Ed25519 check of the quote from the
   transaction's instructions. Whether it finds that check when it is itself called by
   another program has to be shown on a local SVM first.
2. **A quote for the authority.** The house's quote names one taker and is good for about 30
   seconds. A keeper asks `kpi-rfq` for a quote that names the authority, and the rebalance
   must hold the quote to the rule: the contract, its strikes against the index, the side
   and the units.
3. **The rent of a stake,** which the authority would pay, so `Create` gives it more
   lamports.
4. **Where a claim is paid.** `Claim` pays the taker. For a vault that must be its cash, or
   `Collect` has to bring it there.
5. **The worth of an open stake at a settlement.** A vault is valued at the index, never at
   the mark. A stake in a contract that has not settled has no value by that rule yet. One
   has to be chosen: what was paid for it, or the split the slope would make at the index
   now. This is a decision for Ben.
6. **Money that is locked.** A written option locks the whole of what it can pay. That money
   is not margin and not cash, so a settlement's gate and the margin's rule both have to
   count it.

## 10. Where the build differs from section 6

1. **`Initialize` and a Config account are added.** Section 6.1 has neither. Without them the
   program could not tell the platform from a stranger who brings a perps program of their
   own, since the platform's key is kept in the perps program's config. The upgrade
   authority names the platform and the one perps program, once.
2. **`Settle` moves no money, and `Pay` deals deposits too.** Section 6.1 has `Settle` take
   the deposits in and pay the withdrawals, and `Pay` send a settled withdrawal. One
   instruction cannot read every holding, so `Settle` fixes the settlement's numbers and
   `Pay` deals each holding from them: the shares of a deposit, what the cap sent back, and
   the money for the shares burned. The next settlement waits until every holding with a
   request is paid.
3. **A settlement epoch is the vault's period on the cluster's clock.** Section 6.1 says
   "once a week's epoch is final". The vault program does not read the index program, so it
   cannot know that an observation is final. It counts whole periods since 1970, and it
   refuses terms older than a bound the platform sets for the vault. When in the epoch the
   settlement is sent is the keeper's choice, as section 6.2 says of the crank.
4. **`Rebalance` takes a side and a size, and keeps the margin.** Section 6.1 says it trades
   toward the rule and refuses a side or size the rule does not give. Here whoever sends it
   names the side and the lots, the program refuses any that are not toward the target or
   are past it, and the same instruction then brings the margin to 1x. Section 6.2 says the
   margin is the vault's whole value and does not say which instruction puts it there.
5. **The 1% is the perps program's limit price.** The vault sets the limit and the perps
   program refuses the fill, with its own error code. The vault program checks after the
   call that the position moved toward the target and not past it.
6. **The yield lock follows the value at every rebalance, and the basket at a settlement.**
   Section 6.2 says "set again each epoch" for the first and "at each weekly settlement" for
   the second. A basket's target is also held to what the vault can pay when it is traded
   (section 6.2 here), which section 6 does not say and "1x in total" needs.
7. **The cap is dealt in proportion at the settlement.** When the deposits that wait would
   pass the cap, each is taken in the same proportion and the rest goes back by `Pay`, as
   the gate deals withdrawals. A vault above its cap by what it has made keeps it.
8. **A least deposit.** `Create` sets one. Every holding with a request has to be paid
   before the next settlement, so a request costs a keeper a transaction, and the least
   deposit puts a price on making one.
9. **`CancelDeposit` returns the whole deposit, and `AskWithdraw` sets the mark** in place
   of the one before, so a depositor can lower it or take it away before the settlement.
10. **`Collect` is added** (section 2).
11. **The bound of section 6.2 is a test, not a check on chain.** "The build checks that
    bound against the keeper's rule before the vault is offered": the test of section 6.3
    does, with the collar and the margins of the zKPI instance. `Create` does not check a
    market's collar or margins, which the platform can publish anew at any time.

## 11. Points for Ben

1. **A holder who is alone never gets all of it out.** The gate pays at most a quarter of
   the vault's value at a settlement, and the rest waits. So a vault whose holders all leave
   pays a quarter of what is left each week, and a vault worth less than four raw units
   pays nothing. That is the rule as section 6.1 has it. A rule for the last holders would be
   a change to it.
2. **A settlement waits for every payment.** If a `Pay` cannot be made, because a position
   cannot be reduced to free the cash or an owner has no token account, the next settlement
   waits. A keeper can make an owner's token account, which costs it the rent. A request
   that could never be paid would stop the vault's settlements.
3. **A vault is as large as the house lets a trader be.** The house's bound on devnet is 20
   lots net a market. A rebalance past the house's limits is refused by the perps program.
   The cap of each vault should be set inside what 20 lots are worth at its market's index.
4. **A rebalance costs up to 1% of what it trades,** and the holders bear it together. A new
   deposit is priced at the index and then traded in at the curve, so those already in pay
   part of the spread of trading it in. A vault charges no entry fee that would cover it.
5. **Anyone can send a rebalance at any time.** It only trades toward the rule and within 1%
   of the index, so the most a sender can cost the vault is that 1% on the gap there is.
6. **The worth of an open option** (section 9.2, point 5) is to be decided before the option
   rules are built.

## 12. Checks

Run on this machine on 29 November 2026. Nothing was sent anywhere.

| Check | Result |
| --- | --- |
| `cargo test -p whether-program-core` | 81 passed, 22 of them in the library: the vault's 16 and 6 others |
| `cargo test -p whether-vaults` | 5 passed |
| `cargo test -p whether-vaults-tests`, after the SBF build | 13 passed |
| `cargo test -p whether-perps-collateral-tests` | 69 passed and 2 ignored, as before: that program is not changed |
| `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` on the two new crates | clean |
| the ten Kani harnesses, `cargo kani -Z stubbing --harness ...` | 10 verified, 0 failures, every cover reached, in 4 minutes |
| `python -m pytest -q`, without `tests/test_zkpi_*`, which were being changed at the time | 555 passed, 1 skipped, 1 failed: `test_every_harness_is_in_the_write_up_and_no_other`, for three harnesses of the option contract that `docs/formal_verification.md` does not list yet. The ten of the vault are listed |

The SBF build of the vault program is 116,744 bytes. `program/build-sbf.sh` builds it and
`program/sources-hash.sh` counts its sources. Only the vault program was built here, so
`program/target/deploy/sources.sha256` is from before: `./build-sbf.sh` run whole writes it
again. `program/verify-core.sh` was not run whole: it takes about half an hour and another
change to `program/core` was in progress.

## 13. Since: the services and the pages

The program is as sections 1 to 12 have it: nothing of `program/vaults` or of
`program/core/src/vault.rs` was changed. What section 9.1 lists under "The services" is now
built beside it: `vaults-setup`, the crank `vaults-keeper`, the service `vaults-api` that a
depositor's browser talks to, the Strategies and Portfolio pages, and the units that run
them on a host (`docs/zkpi_services.md`, section 10). None of it is deployed. The steps
that would put the program on devnet are Ben's, in `docs/zkpi_devnet.md`, sections 19 and
20.

One thing the services found of point 3 in section 11. A cap inside the house's 20 lots is
not enough for a vault to reach its target: the house's curve must also fill within a
hundredth of the index. With the house's present settings it does for SOL-APY-PERP and only
in part for the two others (`docs/zkpi_services.md`, section 10.2).
