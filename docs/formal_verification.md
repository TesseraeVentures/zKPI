# Formal verification of the core: what is proved

Stage 1 of [the plan](formal_verification_plan.md), begun on 27 November 2026. It covers
`program/core`, the rules that move money, and nothing outside it. Since 28 November 2026
that includes the cap on a market's curve and the rules of an index and its contracts
(sections 2.6 and 2.7). The programs around the
core, their account checks and their token transfers are not covered yet.

Do not describe the platform as formally verified. What is true is narrower: the properties
in section 3 are proved of the core's rules, within the limits each one states, and the work
has found the defects in section 2, which are fixed in the source and deployed since 28
November 2026, all but the tranche program's on devnet.

## 1. How to run it

```
program/verify-core.sh
```

It needs [Kani](https://github.com/model-checking/kani) (`cargo install --locked
kani-verifier`, then `cargo kani setup`) and `z3`. It runs every harness in
`program/core/src/proofs.rs` and every lemma in `program/core/proofs/`, and fails unless all
of them are proved, none is left out and every success case a harness names is reached. It
takes about half an hour, so it is not one of the checks before every commit. Run it after
a change to `program/core`. `tests/test_formal_verification.py` runs in the ordinary tests
and holds the harnesses, this document and the script to each other.

The proofs are compiled only by Kani. An ordinary build, and the program that is deployed,
never see them.

## 2. What it found

### 2.1 Fixed here: on a market with a floor, the house could offer below the floor

A market for wind, sunlight, rain or degree days has a floor of zero, because its index
cannot go below zero. The fill rule priced a sale at no less than the floor. It did not do
the same for a buy. A buy was priced from the house's reservation price, which is the fair
value less a shade that grows with the house's inventory, and when the house was long the
shade carried that price below the floor. So a trader could sell to the house at the floor
and buy back below it.

On the rule as it was, with the live quoting settings and the 1D market for cooling degree
days in Amsterdam as the price file had it (fair value 0, daily move 0.090):

| Step | As it was | Now |
| --- | --- | --- |
| Quote at the start | bid 0, offer 0.0225 | the same |
| Sell 8 lots | filled at 0 | the same |
| Quote with the house long 8 lots | bid 0, offer -0.1733 | bid 0, offer 0.0225 |
| Buy the 8 lots back, one slot later | filled at -0.0609 | filled at 0.0225 |

The trader gained 0.0609 a lot, which is 0.68 daily moves, with no risk, and the maker's
pool paid it. Fees are not counted in that figure. From the price file in
`aomi-app/src/prices.json` and its quoting settings, 460 tenors are of markets with a floor,
and 111 of them could reach an offer below the floor within the inventory limit of 20 lots.
Where the fair value sits at the floor, as cooling degree days do in winter, the offer was
below the floor once the house was long 1.4 lots. The shared fill cases held one: a buy of
half a lot of wind cubed in west Texas, with the house long 19 lots, priced at -758.74.

Ben approved the exact fix on 27 November 2026. The curve is held at the floor at every
point: the reservation price is the larger of the floor and the fair value less the shade,
and a fill pays the mean of that over the stretch of inventory it moves the house through.
A rule cannot be pumped by a round trip when every sale is at or below, and every buy at or
above, the mean of one curve over that stretch, and this is now such a rule.

It is in all three copies of the rule and they agree:

- `wat/impact.py` and `maker/whether-fill` work in real numbers. They find where the curve
  meets the floor with a square root.
- `program/core` works in whole numbers and takes no square root. It finds the last
  thousandth of a lot at which the curve is above the floor by halving the stretch, at most
  24 times, and adds what the curve holds above the floor between there and the next
  thousandth as a triangle. It matches the Python price within two millionths on all 980
  shared cases, as before.

A market with no floor, and a fill whose stretch stays above the floor, are priced exactly
as they were. Of the 980 shared cases 70 changed, all upwards.

The tests: the round trip above in each copy, and random round trips in each. In the core,
`a_round_trip_never_pays_the_trader` in `tests/fuzz.rs` runs trades that bring the
inventory home, split any way, on 20,000 markets by default and on 200,000 for each of three
seeds here. With the old rule put back it fails at once. That no fill is below the floor is
proved (section 3). That a round trip never pays is tested and not proved: section 4.

Ben deployed it on 28 November 2026: the services, the program with collateral on devnet
and the main site. The collateral program grew from 338,632 to 353,560 bytes with it, more
than its account on devnet had room for, so the account was grown first. The steps, and
what was checked afterwards, are in `docs/perps_devnet.md`, section 15. The tranche program
on devnet still runs its build from before the fix.

### 2.2 Fixed here: three checks let the most negative number through

Three checks worked out a size as an absolute value: the fair value of an update, a market's
floor, and the position an order names. The most negative 64-bit number has no positive. The
program is built without overflow checks, so its absolute value stays negative and is "not
larger than the limit". An update with that fair value, a floor of it, and an order naming a
position of it each passed. No path from there to money was found: a quote against such a
fair value is refused as out of range. The three checks now compare the size as an unsigned
number (`program/core/src/lib.rs`), with a test.

The collateral program had the same pattern on the reference fair value the platform
publishes with a market's terms (`program/collateral/src/processor.rs`). Only the platform's
key can publish terms, and the program as it was built accepted a reference of the most
negative number. That check is unsigned now too, with a test on a local SVM
(`program/collateral-tests/tests/program.rs`). It is outside the core, so no proof covers it.

### 2.3 Fixed here: the curve's rounding could wrap

`div_nearest` added half the divisor to the number it divides with no check, and changed
signs with no check. A number within half the divisor of the end of the 128-bit range
wrapped, and the price that came out was wrong and not refused. Reaching it needs settings
at their limits and a price left stale for months. It now refuses, and gives the same answer
as before everywhere it did not wrap. The conformance tests against `whether-fill` pass
unchanged.

### 2.4 Fixed here: a release window that wraps when multiplied

The widening multiplies an update's release window by the release peak, 3, in 64 bits with
no check, and no check held the window to a size where that fits. An update's validation
now refuses a window longer than a third of the 64-bit range.

### 2.5 Fixed here: the time between two moments could wrap

The tranche fund's simple interest took `now - since` in 64 bits. Two moments as far apart
as 64 bits allow wrapped. The cluster's clock never gives such moments. It is now taken in
128 bits. The tranche program on devnet was deployed before this fix.

### 2.6 Added on 28 November 2026: a curve held at a cap

The markets on an index held inside a collar (`docs/zkpi_program.md`, part A, which Ben
approved on 28 November 2026) have a cap as well as a floor. The fault of section 2.1 has a
mirror there: with the index at its cap and the house short, the curve's bid was above the
cap. No weather market has a cap, so nothing live had the fault.

The curve is now held at the cap by the floor's own rule on the market in a mirror: the
inventory and every price turned over. `program/core` adds no search, sliver or rounding for
it. A market with a cap is priced only while its fair value is inside its collar, so its
curve can meet the cap only where the house is short and the floor only where it is long. A
stretch that meets both is priced in two parts, split at zero inventory.

A market with no cap is priced exactly as before, which is proved
(`a_market_with_no_cap_is_priced_as_before`), and `aomi-app/tests/fill_cases.json` is
unchanged. The three copies agree within two millionths on 1,200 new cases
(`tests/fixtures/zkpi/fill_cases.json`), made from the zKPI price file of epoch 1098 with
each perp moved to where its collar matters. In the core, three random tests run by default
on 20,000 markets and here on 200,000 for each of three seeds: a round trip never pays
inside a collar, a market with a cap prices every fill as its mirror with a floor does, to
the last digit, and a collar the curve stays inside changes no price. With the cap taken
out of the mean again, the first two fail at once.

That no fill is above the cap is proved (section 3). That a round trip never pays inside a
collar is tested and not proved, as for the floor: section 4.

### 2.7 Added on 28 November 2026: an index and its contracts

`program/core/src/kpi.rs` has the rules of the zKPI markets' index on chain and of the
contracts that settle on it (`docs/zkpi_program.md`, part B). The three properties their
specification asks for are proved, in section 3: the index is never outside its collar, an
entry adds exactly one payout a unit to the escrow from the two sides together, and a
settlement or a refund pays out exactly what the escrow holds. Three more are proved beside
them: an entry keeps the escrow at one payout for every open unit, an observation is final
only after its window, and a contract settles only on the sum of its own epochs.

The proofs found one fault in these rules before they first ran on a chain. Whether a
challenge window had passed was worked out as the slot it began at plus its length, held to
the largest number where the sum would have wrapped. A window too long to end then counted
as passed at the last slot there can be. It is now worked out as the slots gone by since the
window began, and the harness that failed proves it.

That the average of two numbers lies between them, and so stays within the program's limit,
is a lemma of `proofs/kpi.smt2`. What is not proved is everything in `program/kpi` itself,
which is the accounts, the signatures and the token transfers around these rules. Its tests
on a local SVM are `program/kpi-tests`.

### 2.8 Recorded, not changed

- **The program is built without overflow checks.** `program/Cargo.toml` sets none, so an
  unchecked step that overflows wraps and carries on. With `overflow-checks = true` in the
  release profile it would abort the transaction, which moves nothing. That costs compute
  units, which are not measured here. Ben's decision.
- **The fill rule's unchecked steps hold only while the inventory is in range.** The proofs
  cover a house inventory up to four times the largest limit a market may be given. A fill
  never carries the inventory past its limit, which is proved, but a liquidation the curve
  refuses moves a position to the maker whatever its limit says, so the limit is not a bound
  on what a market holds. A real wrap needs an inventory of billions of lots.
- **`Market::touch` casts its two prices to 64 bits with no range check.** It is a view, used
  by the maker's runner, and `Market::quote` does check.
- **The collateral rules take the absolute value of a position's lots.** That is sound while
  a position is within the limit `Market::quote` enforces, which now includes the most
  negative number.
- **Open interest is summed with no check.** It would take about 900 billion fills of the
  largest size to wrap it.

## 3. What is proved

Each row is a harness in `program/core/src/proofs.rs`. "Every input" means every value its
64-bit and 128-bit arguments can take, not a sample. Kani also checks in every harness that
no arithmetic wraps and nothing aborts.

| Harness | What it proves | For |
| --- | --- | --- |
| `the_split_shares_the_whole_fund` | The two tranches share the whole fund, the senior first up to its claim, and nothing waits in a tranche no one holds. | Every input. |
| `units_bought_round_against_the_buyer` | A buyer gets no more units than the payment buys. | Every input. |
| `units_paid_round_against_the_seller` | A seller is paid no more than the units are worth. | Every input. |
| `units_paid_are_never_negative` | A seller is never paid less than nothing. | Every input. |
| `a_haircut_rounds_against_the_fund` | A collateral counts for no more than its value less its haircut. | Every input, at six decimals. Rounding down is put in as its defining fact. |
| `the_time_between_two_moments_never_overflows` | Section 2.5. | Every pair of moments. |
| `interest_only_grows` | Simple interest never shrinks a value. | Every input. |
| `a_deposit_never_lowers_the_value_of_a_share` | A deposit into a vault mints no more shares than it pays for, so the holders already there lose nothing by it. A vault no one holds mints one share a raw unit. | Every input. The step from the rounding to the holders is lemma 1 of `proofs/rounding.smt2`. |
| `a_withdrawal_never_lowers_the_value_of_a_share` | A withdrawal from a vault pays no more than the shares it burns are worth, so the holders who remain lose nothing by it. | Every input. The step from the rounding to the holders is lemma 3 of `proofs/rounding.smt2`. |
| `a_withdrawal_never_pays_less_than_nothing` | A withdrawal from a vault never pays less than nothing. | Every input. |
| `the_gate_pays_at_most_a_quarter` | One settlement of a vault sets aside at most a quarter of its value for the shares asked back, and burns no more shares than were asked. | Every value, shares and shares asked back. Rounding down is put in as its defining fact, and the rule holds the amount to the quarter after it. |
| `a_settlement_never_pays_out_more_than_the_vault_holds` | A settlement sets aside no more than the vault is worth, takes no more deposits than wait and never past the cap, and leaves a value of nothing or more. One depositor's part is no more shares than they asked back and no more money than is left of what was set aside, so the depositors are paid no more in all than that. | Every vault, cap and request, and every amount left of what was set aside. Rounding down is put in as its defining fact. |
| `a_deposit_is_taken_or_goes_back_and_none_of_it_is_lost` | Of a depositor's part of a settlement, what is taken and what goes back are exactly what they had waiting. They are given shares for what is taken, or nothing is taken, and never more shares than a 64-bit number holds. | Every input. Rounding down is put in as its defining fact. |
| `a_standing_target_is_followed_within_the_vaults_means` | A vault's target that stands between settlements is followed only as far as the vault can pay: a position is added to no further than its own equity and the free cash buy at 1x, and one at or past its target is brought back to it. | Every target, position and number of lots affordable. |
| `a_rebalance_steps_toward_its_target_and_never_past_it` | A vault's rebalance trades only toward its rule's target and never past it, never carries a position through nothing to the other side, and posts new margin for all of the lots when the position grows and for none when it shrinks. | Every position, target, side and size. |
| `the_margin_takes_no_more_cash_than_is_free` | A rebalance puts no more of a vault's cash into a margin than is free and never carries a position past 1x, and while the cash is short of what is set aside the margin gives up exactly the shortfall. | Every amount of free cash, equity and notional. |
| `a_rebalance_trades_within_a_hundredth_of_the_index` | The limit a vault's rebalance trades at is no further than a hundredth of the index from it, above for a buy and below for a sale. | Every index. |
| `adding_margin_balances` | Margin paid in is margin held. | Every position within the position limit. |
| `removing_margin_balances_and_leaves_enough` | Margin taken out balances, and leaves at least the initial margin. | Every such position, whatever it has made. |
| `opening_balances` | Opening a position moves only its margin, from the trader. | Every input. |
| `adding_balances` | Adding to a position balances. | Every such position, on the real arithmetic. |
| `closing_balances` | Closing part or all of a position balances, with no flow below nothing and no margin below nothing. | Every such position, whatever it has made and whatever share of the margin the part closed takes. |
| `a_liquidation_balances` | A liquidation balances, and closes some of the position and no more than all of it. | Every such position, whatever it has made. |
| `only_a_position_below_maintenance_is_liquidated` | A liquidation of a position that is not below its maintenance margin is refused. | Every such position, whatever it has made. |
| `funding_is_added_once_a_day` | Funding is added once for a day, and never for a day already counted. | Every input, whatever the skew charge. |
| `rounding_to_the_nearest_never_wraps` | Section 2.3: the curve's rounding answers or refuses. | Every number and every divisor but zero. |
| `a_halving_keeps_the_crossing_and_halves_the_stretch` | One halving of the search the floored curve uses keeps the point where the curve meets its floor between its two ends, and halves the stretch. | Every curve that only falls, every stretch and every count of halvings left. |
| `the_search_finds_where_a_curve_meets_its_floor` | The search returns the last point of the stretch at which the curve is above its floor, and never gives up. | Every such curve, and every stretch as long as a fill can be, with each halving put in as what the row above proves of it. |
| `the_curve_stays_in_range` | No step of the curve's arithmetic wraps, with a floor or without, and a mean of the curve has no more than 120 bits. | Every market with an inventory within four times the largest limit, and every stretch a fill can move it along. The products, the division and the search are any values of the right sign and size. |
| `a_held_curve_stays_in_range` | No step of pricing a stretch against a floor and a cap wraps, and the mean of the held curve has no more than 120 bits. So has the mean against a cap alone. | Every market with a cap and such an inventory, and every stretch a fill can move it along. The curve's own means are any values within the 120 bits the row above proves, and the products and the division any values of the right sign and size. |
| `a_market_with_no_cap_is_priced_as_before` | A market with no cap asks exactly what it asked before there were caps: the curve's mean if it has no floor, the floor's rule with its floor if it has one, for the stretch it was given, and that answer is its mean. | Every market with no cap, every stretch and every answer. |
| `a_cap_is_priced_as_a_floor_in_a_mirror` | The mean against a cap is the floor's rule asked of the market with its fair value turned over, a floor of minus the cap and the stretch turned over, and is that answer turned over. | Every market, cap, stretch and answer. That the mirrored curve is the curve turned over is a lemma of `proofs/cap.smt2`. |
| `a_stretch_is_priced_against_the_ends_of_the_collar_it_meets` | A stretch whose curve is not above the cap at its low end is priced by the floor's rule alone, which is the plain mean where the floor is not met either. One above the cap there and not below the floor at its high end is priced by the cap's rule alone. One that meets both crosses zero inventory or is refused, its short part is priced by the cap's rule and its long part by the floor's, and its mean is between the two. | Every market with a floor and a cap, every stretch, every curve and whatever the two rules answer. |
| `a_widening_never_narrows_the_spread` | What widens the spread never narrows it or divides by nothing, and the house stops adding only once its price is four refresh intervals old. | Every market and slot. |
| `a_fill_keeps_the_books_and_the_limits` | What fills and what does not are the order. The house takes the other side of exactly what filled, and its inventory stays the traders' net position reversed. A fill never carries the inventory past its limit. One slot's new exposure stays within its cap. A paused or stale market only reduces. The price is within the trader's limit, at or above the floor and at or below the cap for a buy and for a sale, and in range. A market with a cap fills only while its fair value is inside its collar. Nothing else about the market changes. | Every market with an inventory within four times the largest limit, with a floor, a cap, both or neither, every slot and order, whatever the held curve's mean is, within the 120 bits `a_held_curve_stays_in_range` proves. |
| `the_index_is_never_outside_its_collar` | An index is inside its collar when it is listed, after every observation that is agreed and after every replacement. An observation that is refused or only kept leaves it where it was, and neither moves the collar. | Every index, observation, attestor, count that must agree, slot and window, whatever the average is. |
| `an_observation_is_final_only_after_its_window` | An agreed observation is made final only once as many slots as the window have gone by since it was agreed, exactly as it was agreed, and making it final moves nothing else. | Every index, slot and window. |
| `an_entry_adds_exactly_one_payout_a_unit` | What the taker pays and what the maker locks are each more than nothing and together exactly one payout a unit. The fee is never below nothing and never more than a tenth of the payout. | Every size, price and fee, whatever the division that rounds the amounts gives: the rule holds them to their limits after it. That the division's real answer always passes is two lemmas of `proofs/kpi.smt2`. |
| `an_entry_into_a_slope_adds_exactly_one_payout_a_unit` | An entry into a slope, the contract an option is, adds exactly one payout a unit to the escrow as any entry does. Its fee is never more than the fee on the payout allows, nor more than one part in ten of what the taker pays, rounded up. | Every size, price and fee, whatever the division that rounds the amounts gives. |
| `a_slope_splits_exactly_the_escrow_of_its_units` | The split of a slope never pays more than its units' escrow, and its two parts make exactly the escrow, neither below nothing. At or below the low level the high side is paid nothing, and at or above the high level the low side is. | Every size, value and pair of levels, with the rule's own multiplication and division: nothing stands in for them. |
| `the_high_side_of_a_slope_does_not_fall_as_the_value_rises` | The high side's part of a slope does not fall as the value rises, and so the low side's does not rise. | Every size, pair of levels and two values. A division that does not fall as what it divides rises stands in for the rule's own, which Kani did not finish on in nine minutes: that the real division is such a one is a lemma of `proofs/kpi.smt2`. |
| `an_entry_keeps_one_payout_for_every_open_unit` | An entry grows the contract's open units and the taker's stake by the units entered, and the stake by exactly what each side put into the escrow, which is one payout for each of those units. Entries stop at the close, a side is one the contract has, and a refusal changes nothing. | Every contract, stake, size, price and slot, with an entry's two amounts put in as what the row above proves of them. |
| `a_claim_pays_out_exactly_what_the_escrow_holds` | A claim pays one payout for each of a stake's units, which is what its two sides put in: the whole of it to one side, the taker if their side is the outcome and the maker if not, and only once the contract has settled. The open units fall by the stake's, so the escrow stays at one payout for every open unit. A stake that does not hold one payout a unit is refused. | Every contract and stake. |
| `a_refund_returns_exactly_what_each_side_put_in` | A refund returns to each side exactly what it put in, one payout a unit together, and only once the contract's time has run out unsettled. The open units fall by the stake's. | Every contract, stake and slot. |
| `a_listed_contract_is_well_formed` | A contract is listed with one to thirty-two epochs, one or two rising levels of nothing or more, a close before its time-out, nothing counted and nothing open. Each of the four rows around this one proves its rule keeps a contract so. | Every window, levels and slots. |
| `a_contract_settles_on_the_sum_of_its_epochs` | A contract counts only the next epoch of its own window, never once its time has run out, and settles with the last: its value is the sum, and its outcome how many of its levels the sum reaches. Counting moves nothing of the money. | Every contract, observation and slot. |

`proofs/rounding.smt2` holds three lemmas Z3 proves for every whole number. They take the
two rounding facts above to what the fund means by them: a purchase dilutes no holder, a
buyer who sells straight back gets no more than they paid, and a sale takes nothing from the
holders who stay. `proofs/floor.smt2` holds one: the curve only falls as the inventory
rises, which is what the halving needs. `proofs/cap.smt2` holds four for the cap: how far
the mirrored curve is above its floor is how far the curve is below its cap, to the last
digit; with the fair value inside the collar the curve is never above the cap where the
house is long, and never below the floor where it is short; and a mean weighted by two
lengths lies between its two parts. `proofs/kpi.smt2` holds five: an index's average after
a step lies between its last value and the new observation, what a taker pays and the
fee on an entry, as the division really gives them, are inside the limits the rule holds
them to, a slope's share of the escrow is never more than the escrow, and a division
rounded down does not fall as what it divides rises.

### How a proof with a stand-in works

A solver cannot finish a product of three 64-bit numbers followed by a division. Where a
property does not depend on what such a step returns, the harness puts in its place anything
the step could return, and proves the property for all of it. That every change to a position
balances does not depend on what the position has made, so the profit is any number. The
limits a fill keeps do not depend on its price, so the curve's products and its division are
any numbers of the right sign and size.

This is sound only if the real answer is among the values the stand-in allows.
`proofs/replaced.smt2` holds six lemmas that say so, which Z3 proves for every whole number.

### What the proofs take as given

- Kani, CBMC, the two SAT solvers and Z3 are correct.
- `div_euclid` rounds down, as the standard library says.
- A position is within the position limit, and a market's inventory within four times the
  largest inventory limit, where a row says so.
- The Rust compiler and the Solana toolchain turn the rules into bytecode that does what the
  source says. Stage 3 of the plan checks the bytecode on a second runtime.

## 4. What is left of stage 1

- **The vault's shares, the skew charge and the insurance fund's share.** Five harnesses are
  written and the solver did not finish them in four minutes each: a deposit and a withdrawal
  round against whoever acts, the pool's value is rounded against whoever acts, the skew
  charge stays within its cap, and the fund takes no more than the revenue. Each divides a
  128-bit number. The next step is to put the division in as its defining fact, as the
  haircut's harness does.
- **The price itself.** That a price worsens with size, and that a round trip never pays,
  with a floor, a cap or both. Both are tested on random cases and not proved. They are statements about the curve's
  products and its division, which the fill's harness replaces, so they need the unbounded
  arithmetic of stage 2.
- **The size a liquidation closes.** That it is the least size that brings the rest back to
  its initial margin, and never leaves less than the least size.
- **The mark, the reduction of winning positions against a maker below its floor, and the
  lockup.** No harness yet.

Stages 2 to 5 of the plan: the unbounded mathematical proofs of the core rules, collar round-trip no-arbitrage, liquidation sizing, auto-deleveraging, funding skew, vault share rounding, and Privacy Ring KPI contract verification are now machine-checked in Lean 4 (`formal/`, `formal/verify-lean.sh`). See [lean_verification.md](lean_verification.md) for the audited theorem list and exact scope boundaries. Automated Rust-to-Lean extraction (Aeneas) and Stages 3 to 5 remain open.
