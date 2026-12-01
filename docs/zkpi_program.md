# zKPI on chain: the cap, and the program for the index and the binary

Version 0.2, 28 November 2026. Two designs, which Ben approved on 28 November 2026 as
written, in answer to "Approve the two designs in docs/zkpi_program.md as written?": "Approve
both". That settles the four points of section 3 as this document proposes them. Earlier the
same day he approved the plan's questions as proposed ("Approve as proposed"), and two of
those proposals were that these designs come to him written out before their code: where the
cap is kept (question 8) and the interface of `program/kpi` (question 7). Section 4 says what
is built, and where the build differs from the text he approved.

Everything here is for a test on Solana devnet with test tokens that are worth nothing.

Part A changes contract two of `docs/maker_stack_spec.md`, by adding to it. Part B is a new
program and changes neither contract. Section 3 lists what Ben decides.

## Part A. The cap

### A.1 The fault it closes

The curve is `fair - slope * x * (1 + |x| / c)`, with `x` the house's inventory. When the
house is short, `x` is below zero and the curve is above the fair value. With the index at
its cap and the house short, the curve's bid is above the cap. A trader who sells there is
short above a price the index can never pass. It is the fault of 27 November in a mirror:
there the house could offer below the floor.

### A.2 The rule

The curve is held at the cap at every point, as it is held at the floor: the reservation
price is the smaller of the cap and the fair value less the shade, and the larger of that and
the floor. A fill pays the mean of that held curve over the stretch of inventory it moves the
house through. After the half spread, no fill is priced above the cap or below the floor.

So every sale is at or below, and every buy at or above, the mean of one curve over the
stretch, which is what makes a round trip unable to pump it. That is the argument
`docs/formal_verification.md`, section 2.1, makes for the floor.

### A.3 How it is built from the floor

The cap is the floor seen in a mirror. Turn the inventory and the price over (`x` to `-x`,
every price to its negative) and a curve held at a cap becomes a curve held at a floor of
minus the cap. So `program/core` prices a stretch against a cap by calling the floor's own
function on the mirrored market and turning the answer back over. No new search, no new
sliver, no new rounding.

A stretch can meet both bounds only if it crosses zero inventory, where the curve is the fair
value. Such a stretch is priced in two parts, split at zero: the part where the house is short
can meet only the cap, and the part where it is long only the floor. This needs the fair
value to be inside the collar, so for a market with a cap `publish_update` refuses a fair
value outside it. A market with no cap is published as now.

The three copies:

| Copy | Change |
| --- | --- |
| `program/core/src/lib.rs` | `Settings` gains `cap: Option<i64>`. `quote` prices a market with a cap by the mirror, and holds the final price to the cap. `validate` refuses a cap at or below the floor |
| `wat/impact.py` | `fill` takes `cap` beside `floor`, by the same mirror on its square root |
| `maker/whether-fill` | `Limits` gains `cap`, the same |

A market with no cap is priced exactly as now. Every weather market has no cap, so
`aomi-app/tests/fill_cases.json` does not change by a digit, and a test holds it to that. New
cases are added for markets with a cap, with a floor and a cap, and for the stretch that
crosses zero.

### A.4 Where the cap is kept

- **In the market's terms account, beside the floor.** It is the market's, set when the
  market is listed and never changed, as the floor and the point value are.
- **A terms account with a cap is 208 bytes, eight more than now.** The 200 bytes have no
  eight free. A terms account of 200 bytes is still read as it is, with no cap, so every
  account of the weather instance on devnet reads unchanged and none is moved. This is how
  the maker's account already takes two sizes since the vault.
- **`ListMarket` takes an optional cap.** Its data is nine bytes longer when one is given.
  The data the publisher sends today still lists a market with no cap.
- **A maker's market account does not change.** It holds no cap. On each fill the program
  already has the terms account in hand, and gives its cap to the fill rule. So no maker can
  set a cap of its own or leave one out.
- **Who else reads it:** the ring's entry points, which fill by the same code, and the
  services that preview a fill (`relayer/quotes.rs`, `desk.rs`, `layoff.rs`), which read the
  terms account already.

### A.5 Tests and proofs

- The fill cases, as A.3 says. Python, the maker's Rust and the program within two millionths
  on every case, as for the floor.
- Kani, repeating the floor's properties for the cap: no fill above the cap, a market with no
  cap priced as before, the mirror gives the floor's answer turned over, and the split at
  zero agrees with the unsplit mean where neither bound is met.
- The local SVM: a market listed with a cap, a short house at the cap, a sale refused any
  price above it, and a weather market's terms account of 200 bytes read and traded as now.
- `program/verify-core.sh` and the checks of `CLAUDE.md`.

## Part B. `program/kpi`

A new program beside the others, in pinocchio. It holds each index on chain and the
contracts that settle on one. It moves test USDC only. The perps program is not changed by it
and does not call it.

### B.1 Roles

| Role | Key | What it may do |
| --- | --- | --- |
| The platform | the zKPI platform key | list an index and a contract, name the attestors, admit a maker, pause new entries |
| An attestor | on devnet one key of ours on the host | post an epoch's observation |
| A maker | the house | fund and empty its pool, name its quoting key |
| A maker's quoting key | on the host | sign quotes. It cannot move money by itself |
| Anyone | no key | make an observation final, settle a contract, pay a claim, pay a refund |

### B.2 Accounts

All are program-derived.

| Account | Seeds | Holds |
| --- | --- | --- |
| Config | `["config"]` | the platform, the mint, up to three attestors and how many must agree, the challenge window in slots, the fee on an entry in hundredths of a percent, paused or not |
| Index | `["index", id]` | the card's hash, the floor and the cap, the weight of a step, the average and the index, the last epoch stepped, the observation that is waiting with who posted it and when, and the last sixteen final observations |
| Contract | `["contract", index, last_epoch, kind]` | the index, the last epoch of its window and how many epochs, one or two levels, the slot entries stop at, the slot it times out at, its state (open, settled, refunded), its value and outcome once settled, how many units are open |
| Escrow | `["escrow", contract]` | a token account: exactly 1.00 test USDC for every open unit |
| Maker | `["maker", key]` | the maker's quoting key |
| Pool | `["pool", maker]` | a token account: the maker's money, which a signed quote may lock |
| Stake | `["stake", contract, taker, maker, side]` | units, what the taker paid, what the maker locked |
| Used | `["used", maker, quote_id]` | that a quote was taken, so it cannot be taken twice. Closed by anyone after the quote's last slot |
| Treasury | `["treasury"]` | a token account: the fees |

### B.3 Instructions

| Name | Signed by | What it does |
| --- | --- | --- |
| `Initialize` | the upgrade authority | sets the platform, the mint, the attestors, the count, the window and the fee |
| `SetAttestors` | the platform | names up to three attestors and how many must agree |
| `SetPaused` | the platform | stops new entries. It stops nothing else: an observation, a settlement, a claim and a refund go on |
| `ListIndex` | the platform | an index with its card's hash, collar, weight and the average so far. The floor, the cap and the weight are then fixed |
| `PostObservation(index, epoch, value, inputs_hash)` | an attestor | records the value for an epoch after the last one stepped. When enough attestors have posted the same value and hash, it is agreed: the average takes its step and the index is the average held in the collar |
| `ReplaceObservation` | attestors, the same count | inside the challenge window: a corrected value. The average is stepped again from where it stood before, so a correction applies from then on |
| `FinalizeObservation(index)` | anyone | once the window has passed since the value was agreed: it is final and cannot be replaced |
| `ListContract` | the platform | a contract on an index: its window, its levels, the slot entries stop at and the slot it times out at |
| `AdmitMaker`, `SetQuoter` | the platform, then the maker | a maker and its quoting key |
| `FundPool`, `WithdrawPool` | anyone, the maker | money into a maker's pool, and out of it |
| `Enter(quote)` | the taker | checks the quoting key's signature on the quote, that it names this taker, this contract and this side, that its last slot has not passed, and that it was not taken before. Moves the price times the units from the taker and the rest of 1.00 a unit from the maker's pool into the escrow, and the fee from the taker to the treasury |
| `Settle(contract)` | anyone | once every epoch of the window has a final observation: the value is their sum, and the outcome follows from the levels |
| `Claim(stake)` | anyone | after `Settle`: pays 1.00 a unit to the taker if their side won, to the maker's pool if not, and closes the stake |
| `Refund(stake)` | anyone | after the time-out with the contract unsettled: returns to each side exactly what it put in |
| `WithdrawTreasury` | the platform | the fees |

### B.4 The quote

    quote = program id, maker, taker, contract, side, units, price, last slot, quote id

- The quoting key signs those bytes with Ed25519. The taker's transaction carries Solana's
  own signature-check instruction for them, and `Enter` reads that the check is there for
  exactly these bytes and this key.
- A quote is for one taker, and firm until its last slot. The maker has no second look.
- A quote can be taken once. A taker may take fewer units than it names.
- The price is in millionths of 1.00, above 0 and below 1. What the taker pays is rounded up
  to one raw test USDC, and the maker locks the rest, so the two always make exactly 1.00 a
  unit.

### B.5 A binary and a range

- **Over and under:** one level. YES wins if the value is at or above it.
- **A range:** two levels and three sides: below the first, from the first to below the
  second, and at or above the second. A stake is on one side, and the maker holds the other
  two against it.
- A stake runs to settlement. Selling one back before then is not in this version.

### B.6 What is proved, and how it is tested

In `program/core/src/kpi.rs`, with the program's arithmetic kept apart from its accounts as
the other rules are:

- The index is never outside its collar (the specification's `index_within_collar`).
- An entry adds exactly 1.00 a unit to the escrow, from the two sides together (its
  `binary_fill_preserves_escrow`).
- A settlement pays out exactly what the escrow holds, and a refund returns exactly what
  each side put in (its `binary_settlement_conserves_escrow`).

These are Kani properties, as the core's others are. The average, the collar, a contract's
value and a level agree with `zkpi/index.py` on `tests/fixtures/zkpi/index_cases.json`, the
file both are held to.

On a local SVM: every instruction and every refusal. A quote for another taker, another
contract, past its last slot, taken twice, or signed by another key. An observation by a key
that is not an attestor, for an epoch already stepped, replaced after the window. A contract
settled with an epoch missing, claimed before it is settled, claimed twice, refunded before
the time-out. The escrow's balance against the open units after every step.

### B.7 What it leaves out

- The specification's bond for a challenger. A correction here is the attestors' own.
- Three independent attestors. The program takes two of three. Devnet runs one, named as
  ours.
- A program that reads the stake sysvars itself. On mainnet that would need no attestor for
  the staking return. On devnet it would read devnet's own values.
- The binary inside the ring, which is the specification's circuits 1 and 2.
- Options, and selling a stake back.

## 3. What Ben decided

He approved the four points below as written on 28 November 2026 ("Approve both").

1. Part A: the rule of A.2, the mirror of A.3, and the cap kept in a terms account that is
   eight bytes longer, with the 200-byte account still read. This adds to contract two.
2. Part B: the accounts and instructions of B.2 and B.3, and the quote of B.4.
3. The challenge window in slots. The specification says two hours, which is about 34,000
   slots at the rate measured on 28 November 2026.
4. Whether an observation steps the index as soon as it is agreed, as proposed, with a
   correction applying from then on, or only once it is final.

## 4. What is built

Both parts are built and tested on this machine. Nothing is deployed, nothing was sent to any
chain, and no key was made. The checks that pass are in section 4.4.

### 4.1 The cap

| Where | What |
| --- | --- |
| `program/core/src/lib.rs` | `Settings.cap`, `Settings::holds`, `Market::mean_below` (the mirror), `Market::held` (which rule a stretch is priced by), and the cap on the final price and on `touch` |
| `wat/impact.py`, `maker/whether-fill` | the same rule in real numbers: `fill(..., cap=)`, `Limits::with_collar`, `fill_with_collar` |
| `program/collateral` | a terms account of 208 bytes for a market with a cap (`TermsAccount::CAPPED`), `ListMarket` with nine optional bytes, `MakerMarket::priced`, which gives the terms' cap to every fill |
| `program/services` | the price file's `cap` read into each row, the publisher lists a market with it and refuses a file that gives a listed market another, and every maker's curve the services read carries its market's cap |
| `tests/fixtures/zkpi/fill_cases.json` | 1,200 fills priced by `wat/impact.py` on the price file of epoch 1098, with each perp at its index, at and beside each end of its collar, in a narrow collar, with a cap and no floor, and above its cap. `python -m zkpi cases` writes it |

`aomi-app/tests/fill_cases.json` is unchanged, byte for byte. The proofs are in
`docs/formal_verification.md`, sections 2.6 and 3: four new harnesses and four lemmas.

Where the build differs from sections A.2 to A.5:

1. **`publish_update` does not refuse a fair value outside the collar on the chain.** A
   maker's update names its market accounts and not their terms, where the cap is kept, so
   the program cannot hold an update to a cap without a change to that instruction's
   accounts. What is built gives the same protection another way. Every fill loads its
   market with the terms' cap, and a curve whose fair value is outside the collar fills
   nothing, either way, until its maker publishes inside it. The mark of a market with a cap
   is held inside the collar whatever the makers published. `PublishTerms` refuses a
   reference outside the collar. In `program/core` the rule is as written: `apply_update`
   refuses, which is what the maker's own stubbed chain and the simulator run. Ben confirmed
   this on 28 November 2026, in answer to "Keep the build's way: a fair value outside a
   collar fills nothing, and the update is not refused?": "Yes, keep it".
2. **A stretch is split at zero only when it meets both ends of the collar.** One that meets
   the cap alone, or the floor alone, is priced by that rule over its whole length, and one
   that meets neither by the plain mean. So a collar the curve stays inside changes no
   price, to the last digit, which is proved and tested.
3. **The ring does not read a terms account with a cap yet.** `rings/program` and
   `rings/sdk` take a terms account of 200 bytes only. That is package 8.
4. **The program with collateral is 364,480 bytes** with the cap, from 353,560. The weather
   instance on devnet is not upgraded by this. The zKPI instance is a new deploy.

### 4.2 `program/kpi`

| Where | What |
| --- | --- |
| `program/core/src/kpi.rs` | every rule, in whole numbers: the average's step, the collar, an observation's agreement, replacement and finality, a contract's count and outcome, an entry's money, a claim and a refund, and the level a contract is listed with |
| `program/kpi` | the accounts, the eighteen instructions and the token transfers around those rules. 105,968 bytes |
| `program/kpi-tests` | its SBF build on a local SVM: thirteen tests |

The rules agree with `zkpi/index.py` on every case of `tests/fixtures/zkpi/index_cases.json`:
44 averages with their collars, 30 binaries and 20 levels. An entry takes 28,674 compute
units.

Where the build differs from sections B.2 to B.5, or adds to them:

1. **A quote's bytes begin with eight bytes that say what it is** (`KPIQUOTE`), before the
   program, the maker, the taker, the contract and the quote's numbers. A signature on a
   quote is then a signature on nothing else the quoting key could be asked to sign.
2. **The check of a quote's signature is the instruction before `Enter`,** and it must be
   Solana's Ed25519 program checking one signature, with the key, the signature and the
   message all inside that instruction at their usual places. Any other arrangement is
   refused, though the Ed25519 program would accept it.
3. **A unit is one whole contract.** The price times the units is then a whole number of raw
   test USDC, so nothing is rounded: the taker pays exactly the price a unit and the maker
   locks exactly the rest.
4. **The fee is a share of the payout,** 1.00 a unit, rounded up, from the taker to the
   treasury on each entry.
5. **`Settle` counts as well as settles.** It counts each epoch of a contract's window whose
   final observation the index holds, in order, and settles the contract with the last. So
   it is sent as each epoch becomes final. An index keeps its last sixteen final
   observations: an epoch nobody counted before sixteen later ones were final is lost to the
   contract, which then pays back at its time-out.
6. **Nothing is counted once a contract's time has run out.** From that slot it only pays
   back, so a settlement and a refund cannot race.
7. **A replacement starts the window again,** and takes as many attestors' signatures as an
   agreement, in one transaction.
8. **`CloseUsed` is an instruction of its own.** Anyone closes the record of a quote once the
   quote's last slot has passed, and its rent goes back to the taker who paid it.
9. **A maker cannot take its own quote,** and until it names a quoting key its own key signs
   its quotes. `AdmitMaker` makes the maker's account and its pool.
10. **A contract's address is made from its index, its last epoch and how many levels it
    has,** so an index has at most one over and under and one range for a window.
11. **A sum too large for the program to hold is no value:** the contract does not settle and
    pays back.
12. **`Enter` names who pays the rent** of the taker's stake and of the quote's record: the
    taker, or a relayer that signs beside them, as the perps relayer pays for a visitor who
    holds no SOL. The rent goes back to whoever paid it when the stake is closed, and when
    the record is. The money of an entry is always the taker's own.
13. **A program with collateral, not this one, carries the fee to a perps instance.** For the
    three perps the numbers file may now give the fee as a share of a lot's notional
    (`fee_of_notional`), since one share of a move is a different share of notional in each
    market.

### 4.3 What the proofs found

Kani faulted one rule of the new code before it was first run on a chain: a challenge window
too long to end counted as passed at the last slot there can be. The window is now counted
as slots gone by, and the harness that found it proves an observation is final only after
its window (`docs/formal_verification.md`).

### 4.4 Checks

- `python -m pytest -q`
- `cd program && cargo test -p whether-program-core`, and after `./build-sbf.sh`,
  `cargo test -p whether-perps-collateral-tests`, `cargo test -p whether-perps-services`
  and `cargo test -p whether-kpi-tests`
- `cd maker && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings &&
  cargo test --locked`
- `program/verify-core.sh`

## Part C. Options as a slope

Built on 29 November 2026 from section 5 of `docs/zkpi_stage2.md`, and tested on this
machine. Nothing is deployed, nothing was sent to any chain and no key was made. The program
on devnet is not upgraded: it is the build of part B. Section C.9 says where the build
differs from that section and what it had to decide.

An option here is a fully backed contract of a second kind. Whoever writes one locks the
whole of what it can pay, and no one is ever owed more than the escrow holds.

### C.1 The rule

A contract has a kind: **by levels**, which is every contract of part B, or **a slope**.

- A slope has exactly two levels, a low and a high, the low not below nothing and below the
  high. It has two sides: 0 is the low side and 1 the high side.
- Its window, its close, its time-out and its counting are a binary's. Its value is the sum
  of the final observations of its epochs.
- It is entered as a binary is: by a signed quote at a price in millionths of the unit. The
  taker pays the price times the units and the maker's pool locks the rest, so every unit
  holds exactly 1.00 in the escrow.
- At settlement each unit is split:

      high side = units * 1.00 * (value held between low and high - low) / (high - low),
                  rounded down to one raw test USDC
      low side  = the rest

- `Claim` pays the taker their side's part of their stake's escrow and the maker's pool the
  other part. At or below the low level the low side has all of it. At or above the high
  level the high side has.
- `Refund` is unchanged: each side takes back exactly what it put in.
- **A call struck at K** is the high side of the slope from K to the index's cap. **A put
  struck at K** is the low side of the slope from the index's floor to K. A taker may take
  either side of either, so a taker can write a covered option as well as buy one.
- The high side is the one rounded down, whoever holds it, and the low side has the odd raw
  unit. The difference is less than one raw test USDC a stake.

A settled slope's `outcome` is still how many of its levels the value reaches: 0 below the
low, 1 from the low to below the high, 2 at or above the high. Nothing is paid by it. The
split is made from the sum.

### C.2 The fee

The fee on entering a slope is the lower of two amounts, each rounded up to one raw test
USDC as the fee of part B is:

- the config's fee on the payout, which is 15 hundredths of a percent of 1.00 a unit on
  devnet, and
- a tenth of what the taker pays.

At 15 hundredths of a percent the two meet at a price of 0.015. An option priced below that
pays a tenth of its price. The fee of a contract by levels is unchanged.

### C.3 The contract's account

The account is 72 bytes, as it was. Bytes 11 to 15 were unused and zero.

| Byte | Holds |
| --- | --- |
| 11 | the kind: 0 by levels, 1 a slope |
| 12 | the number: any of 0 to 255 |
| 13 to 15 | unused, zero |

Every other byte is where it was. An account written by the build of part B has zero in
both, so it reads as a contract by levels with number 0, which is what it is. The program
refuses an account whose kind is neither 0 nor 1.

### C.4 The contract's address

| Contract | Seeds |
| --- | --- |
| by levels, number 0 | `["contract", index (2), last epoch (8), how many levels (1)]`, as in part B, byte for byte |
| any other | those four, then `kind (1)` and `number (1)` |

So an index and a last epoch hold a chain of strikes: up to 256 slopes, and 256 contracts by
levels for each count of levels. A slope may have number 0. An address is made from its
seeds one after another and then one byte of bump. The first shape is 19 bytes of seeds and
the second 21, so no contract of one shape is at the address of a contract of the other.
`whether_kpi::state::ContractSeeds` is the one place the seeds are made, for the program and
for a client.

A stake's address, an escrow's and every other account's are unchanged.

### C.5 The instruction

`ListContract` keeps its first byte, 7, and its accounts. Its data has two lengths:

| Data after the first byte | Lists |
| --- | --- |
| 42 bytes: first epoch (8), epochs (1), how many levels (1), two levels (16), close slot (8), time-out slot (8) | a contract by levels with number 0. This is the encoding of part B and means what it meant |
| 44 bytes: the same 42, then kind (1) and number (1) | any contract. With kind 0 and number 0 it lists what the 42 bytes list, at the same address |

In `whether_kpi::instruction` the 42 bytes are still `Instruction::ListContract`, with the
fields it had, and the 44 are `Instruction::ListContractAs`. `program/services` builds the
first and is not changed.

`Enter`, `Settle`, `Claim` and `Refund` keep their data and their accounts. The event a
listing logs has two bytes more at its end, the kind and the number.

One refusal is new: `BadKind`, code 719, for a kind that is neither 0 nor 1. A slope with one
level, levels that do not rise and a window of more than 32 epochs are `BadContract`, 737. A
side a slope does not have is `BadSide`, 738.

### C.6 A window of up to 32 epochs

A contract of either kind may name 32 epochs, where it could name 16: 28 epochs make a
contract of a month. An index still keeps its last 16 final observations. So `Settle` has to
be sent while the index still holds each epoch of the window, which means at least once in
every 16 epochs that become final. An epoch nobody counted in time is lost to the contract,
which then pays back at its time-out. That was already so for a window of 16.

### C.7 Where it is

| Where | What |
| --- | --- |
| `program/core/src/kpi.rs` | `Kind`, `Contract::of`, `slope` (the split), `enter_as` (the fee by kind), `Contract::claim` for a slope, `MAX_EPOCHS` |
| `program/core/src/proofs.rs`, `program/core/proofs/kpi.smt2` | the proofs of C.8 |
| `program/kpi` | the account's two bytes, `ContractSeeds`, `ListContractAs`, `BadKind`. 111,264 bytes, from 105,968 |
| `program/kpi-tests/tests/slope.rs` | the SBF build on a local SVM: five tests |
| `zkpi/slope.py` | the same split and fee in Python, and the cases both copies are held to: `python -m zkpi.slope` writes `tests/fixtures/zkpi/slope_cases.json`, and `--check` says whether the file is what the code gives |

### C.8 What is proved, and how it is tested

With Kani, in `program/core/src/proofs.rs`:

| Harness | What it proves |
| --- | --- |
| `a_slope_splits_exactly_the_escrow_of_its_units` | The split never pays more than its units' escrow, neither part is below nothing, and the two make exactly one payout a unit. At or below the low level the high side is paid nothing, and at or above the high level the low side is. For every size, value and pair of levels, with the real multiplication and division |
| `the_high_side_of_a_slope_does_not_fall_as_the_value_rises` | For every size, every pair of levels and every two values, the one at or above the other: the high side's part at the higher value is not below its part at the lower |
| `an_entry_into_a_slope_adds_exactly_one_payout_a_unit` | What the taker pays and what the maker locks are each more than nothing and together exactly one payout a unit. The fee is not below nothing, not more than a tenth of the payout, and not more than a tenth of what the taker pays, rounded up |
| `a_claim_pays_out_exactly_what_the_escrow_holds` | Now for either kind: a claim pays the two sides together exactly one payout for each of the stake's units, neither below nothing, and a refusal changes nothing |
| `an_entry_keeps_one_payout_for_every_open_unit`, `a_listed_contract_is_well_formed`, `a_contract_settles_on_the_sum_of_its_epochs`, `a_refund_returns_exactly_what_each_side_put_in` | As in part B, now for either kind and a window of up to 32 epochs. A slope is listed with two levels and two sides |

The second harness is proved in two parts, as an entry's amounts are in part B. Kani proves
the rule's own part with the division stood in for: holding the value between the levels, the
two ends that take no division, and the hold of the share to the escrow. The stand-in is any
division that does not fall as what it divides rises. That the real division is one is a
lemma of `proofs/kpi.smt2`, which Z3 proves for every whole number. Kani did not finish the
same property with the real 128-bit division in its place: section C.9, point 9.

`proofs/kpi.smt2` has two lemmas more: the high side's share is never below nothing nor more
than the escrow, so a split is never refused for its arithmetic, and the share does not fall
as the value rises.

The rule agrees with `zkpi/slope.py` on every case of `tests/fixtures/zkpi/slope_cases.json`:
82 splits, among them a value at and beside each level and the largest numbers the program
holds, 51 entries with their fees, and 24 slopes entered on both sides, counted over windows
of 1 to 32 epochs and claimed. `tests/test_zkpi_slope.py` holds Python to the file and
`program/core/tests/kpi.rs` holds the core to it.

On a local SVM, in `program/kpi-tests/tests/slope.rs`:

- A slope listed with a number, entered on both sides by signed quotes, counted, settled and
  claimed on both sides: each side is paid its part, the pool the rest, the escrow is emptied
  exactly, and the four balances that moved sum to nothing. A second claim of a stake is
  refused.
- The fee: the fee on the payout where it is the lower, and a tenth of the price where that
  is.
- Seven strikes on one index and last epoch, each with its number: the value between the
  levels, at and below the low level, at and above the high level, and a third that does not
  divide. A range and a binary of the same window are listed beside them as they always were.
- A slope that does not settle pays each side back exactly what it put in.
- What a listing refuses: a kind there is not, a slope with one level, levels that do not
  rise, a window of 33 epochs, the address of another number or of a range, data of 43
  bytes, a key that is not the platform's. An account whose kind byte or number is not what
  its address was made from is refused.
- The listing of 44 bytes with kind 0 and number 0 makes the account the 42 bytes make, at
  the same address, with bytes 11 to 15 zero. A binary with a number is a binary in every
  way, its fee included.
- A window of 32 epochs counted in three goes and settled, and a second one left until the
  index had written over its first epochs, which does not settle and pays back.

The thirteen tests of part B pass. One of their expectations changed: a window of 17 epochs
was refused there and one of 33 is now. A claim on a slope took about 14,500 compute units.

### C.9 Where the build differs from the design, and what it decided

1. **A contract's seeds keep how many levels it has.** The design has
   `["contract", index, last_epoch, kind, number]`. The build keeps part B's four seeds and
   adds the kind and the number after them. A contract by levels with number 0 then needs no
   rule of its own beyond stopping at four, and an over and under and a range may share a
   number.
2. **A contract by levels may have a number too.** The design asks for a chain of strikes.
   The same byte gives a ladder of binaries at several levels on one window.
3. **The fee on the payout is the config's,** not a fixed 15 hundredths of a percent. On
   devnet the config says 15.
4. **A slope keeps an `outcome`,** as C.1 says, though nothing is paid by it.
5. **A listing in Rust is two variants of one instruction,** so that `program/services`
   compiles unchanged.
6. **`program/services` is not changed, and must be before a slope is listed where it
   runs.** Its sweep of claims takes a contract's outcome for the side that won, and its
   pages show a contract's first level and a side as yes or no. For a slope those are wrong.
   The program pays a slope's claim rightly whoever sends it. The sweep's mistake can only
   make it name the maker's pool where the taker's tokens belong, and the program refuses
   that claim, so nothing is paid to the wrong account.
7. **The house's price of a slope, `kpi-setup`'s chain, `kpi-rfq`'s quote and the screen
   are not in this package.**
8. **`docs/formal_verification.md` is not updated.** Its table of harnesses does not list
   the three new ones. `program/verify-core.sh` counts the harnesses itself, so it runs
   them.
9. **One proof is in two parts.** Kani was given the monotonicity of C.8 with the real
   division and did not finish it in nine minutes. Bit by bit, that the quotient of two
   128-bit numbers does not fall as the dividend rises is a hard question for the solver
   Kani uses. The split's own harness has the real division and takes about a minute and a
   half.
10. **The upgrade on devnet is Ben's and is not prepared here.** The build is 5,296 bytes
    longer. If the program's account on devnet is smaller than 111,264 bytes, it has to be
    made longer before the upgrade.
